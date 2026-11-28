# Rootfs public lifecycle foundations

The internal types and store transactions in this increment do not enable a
public rootfs capability. Native adapter projection, worker reconciliation,
public REST/both SDK/CLI acceptance and immutable templates remain required.
The accepted private native gates remain documented in [rootfs-coldboot.md](rootfs-coldboot.md).
These internal foundations are accepted on source868d27f by
[full CI46157959346](evidence/m4-rootfs-public-store-ci-46157959346.json):413
verified inputs and850 Rust/72 SDK passes across two jobs. This is separate from
actual public rootfs backend acceptance.

Schema22 adds `rootfs_snapshot_restorations`, keyed by target, beside the existing
single-use memory restoration table. Its frozen request includes the original
snapshot/reference/source handle, operation, target, resource request and lifetime.
An identity-bound backend materialization acknowledgement is separate from target
activation and from positive target collection. A pending target fences source
content GC until its independent copy is acknowledged or the original target is
positively collected. An active independent target can outlive source content.
The memory restoration primary key and retained-execution foreign keys remain
unchanged. Rootfs targets cannot acquire memory continuation bindings.

Source capture fences are shared across capture kinds. A rootfs source release
requires the original dispatched handle and a trusted backend observation; a
timeout or missing record is insufficient. Re-observing an old recovery cannot
release a later capture. Rootfs Ready manifests contain only the disk digest,
and cannot become Ready while their own source fence remains held. Source release
does not mean content collection. Memory content deletion still requires explicit
original source collection.

Target admission checks current profile capability, availability, feature ceiling,
image/profile/network identity and installation resource limits. Disk-only targets
can request resources different from their source. Cancelled, expired, failed or
collected targets cannot be activated by a late copy result. A repeated exact
request keeps its original target even after source content is collected; a new
target then requires available Ready content. Closed reference records are retained
to preserve identity, with bounded record and pending-copy quotas.

Four tests exercise actual SQLite transactions, source fencing, separate target
references, cancelled/failed dispatch, immutable acknowledgements, foreign keys,
schema21 upgrade preserving existing memory claims, and actual database reopen.
Their recovery/copy/collection observations are synthetic. They establish database
semantics, not actual backend support. Temporary database directories are explicitly
closed and verified absent on success and assertion failure.

The design uses two independently checked upstream references:

- [Pinned OpenSandbox restore admission](https://github.com/opensandbox-group/OpenSandbox/blob/ed0135592d34955b62ceadae90dbc336df7564df/server/opensandbox_server/services/snapshot_restore.py)
  requires Ready artifacts and resolves restore configuration separately from
  requested resources. GoldenHoop validates its own target limits and native copy
  acknowledgements; this reference supplies no KVM fault evidence.
- [Pinned containerd GC and lease documentation](https://github.com/containerd/containerd/blob/610f299141ffb824cca52525f57a581cb8d637fd/docs/garbage-collection.md)
  describes explicit leases/references retaining in-use content and a distinction
  between metadata removal and physical GC. GoldenHoop applies that lifetime
  distinction through durable per-target references and positive original copy or
  collection receipts; it does not implement containerd's GC algorithm.
