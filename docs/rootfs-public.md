# Rootfs public lifecycle foundations

The internal types, native adapter and worker transactions do not yet advertise
a public rootfs capability. A configured actual capability probe and public
REST/both SDK/CLI acceptance remain required, alongside immutable templates.
The accepted private native gates remain documented in [rootfs-coldboot.md](rootfs-coldboot.md).
These internal foundations are accepted on source868d27f by
[full CI46157959346](evidence/m4-rootfs-public-store-ci-46157959346.json):413
verified inputs and850 Rust/72 SDK passes across two jobs. This is separate from
actual public rootfs backend acceptance.

## Accepted native and worker bridge

The native source store now retains source-bound admission and refusal records.
The admission precedes the capture mutex and reservation acknowledgement. A
missing reservation can be permanently closed only under the original VM/quota
locks, after metadata recovery and inventory checks. A foreign source, an
unbound interrupted legacy mutex, contradictory metadata or an existing
reservation cannot supply unused-ID closure. History is bounded and never
evicted to permit identity reuse. The manager exposes an original-operation
reconcile call: an existing capture may recover its source, while an absent
capture is closed instead of receiving a new copy permit.

Source release is projected from the original native journal together with the
producer/recovery state. It remains separate from independent-content collection
and from physical source VM collection. A Ready projection checks the captured
manifest/reference, configured boot and inspector inventory, original source,
source release and the collected inspector result. A closed inspector without an
accepted result yields failure. Provider uncertainty can carry an already
observed source release without claiming that inspection or cleanup succeeded.

Restoration projects an actual running target and its stored independent-copy
acknowledgement, bound to the original operation, generation, native request
digest, source reference and disk digest. A target collected before activation
cannot grant Ready. Native cleanup validates the original boot intent and
positive process/cgroup/root/reference collection. In the pre-journal window it
seals the unused target through the common creation guard; late ordinary or
rootfs creation cannot bypass that closure.

The worker dispatches capture once, inspects prior dispatches and persists source
release independently. Rootfs capture or inspector failure never implicitly
terminates a live source. Deletion during capture is durable intent and retains
the source fence until recovery is observed. A late Ready reply cannot complete
deletion. Fresh restoration uses the frozen store request, verifies the original
copy acknowledgement and pings the target before activation. Cancellation wins
late copy results; transport uncertainty keeps the original target/reference.
Rootfs targets receive no retained execution bindings or ordinary-create fallback.

Ten worker tests exercise actual SQLite and worker reconstruction with synthetic
runtime observations. Four native projection tests use synthetic authenticated
response shapes, and four store-outcome tests use actual local protected files
and a fixture process. These do not establish KVM or public capability support.
The [actual bridge gate](evidence/m4-rootfs-public-bridge-acceptance-summary.json)
passes37 groups on source7beaa708, including native unused capture/target closure,
manager death, original copy observations and the new target collector alongside
the retained independent-boot and partial-copy fault cases. Its424 inputs are
byte-verified; original native/provider/content collection and three target
reference closures are confirmed. Full CI46168892116 passes878 Rust/72 SDK tests
across two jobs on421 verified runtime inputs. Public capability and actual
REST/both SDK/CLI acceptance remain separate.

Public capture/restore of prepared-image sources remains explicitly unsupported
until its separate origin projection is implemented and accepted. This does not
remove prepared images, templates, volumes or the remaining M4-M6 roadmap work.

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
