# Native template content references

Native template content references are [integrated and verified on main](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-pins-main-integration.json).
Merge fb049a7 passes [main CI 46200291255](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-pins-main-ci-46200291255.json):
904 Rust/72 SDK checks on the same 431 runtime inputs. All 454 inputs from
the 17-group actual KVM gate remain unchanged. The completed candidate
[checkout and owner resources are positively absent](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-pins-worktree-collection.json);
3947 tracked files remain in the immutable ancestor source and all three
final delivery files are byte-exact in committed main. Useful caches and
validation evidence remain available. Public template catalog, normalized
spec validation, version publication/allocation, volume snapshots, final
combined M4 stage and M5-M6 remain required.

This native storage foundation is [accepted](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-pins-acceptance-summary.json)
on sourceaf95b18 by17 actual KVM groups with Complete collection and904 Rust/72 SDK
CI checks on431 runtime inputs. It covers held/closed references, verified
prepared content, independent guests, source/content GC and two full-capacity
manager/worker recoveries. Public template catalog, normalized-spec validation,
version publication and allocation remain unimplemented. Volume snapshots and
the full M4-M6 work in [the roadmap](roadmap.md) remain required.

A `RootfsContentPin` binds the installation and exact rootfs reference, stable
template ID, immutable version ID, publication operation and normalized-version
digest. Every ID is nonnil and every digest is canonical lowercase SHA256. The
version ID selects one permanent record. Reusing it with another template,
publication, source or version digest is Conflict. A closed identity never
becomes a fresh hold, including after source content is collected.

The store reserves a Held reference under its original quota mutex, after
validating Ready source metadata and the protected guest boot contract. This
mutation finishes before the manager yields to a bounded verification worker.
The worker hashes the actual immutable disk while closure and GC are excluded.
Only its fresh Held response has `content_verified=true`. Ordinary inspection,
reservation metadata and Closed responses do not claim verified content.

Held version references have no automatic process or lease timeout. Manager
death cannot retire a published version. They keep only their referenced source
content; unrelated captures can still be collected. Disk-byte accounting remains
per captured object, with separate bounds of128 active version references and
8192 permanent records. Existing independent-boot handoff references remain
separate. Closing a version releases that logical hold; physical GC still checks
the original producer/inspector ownership and all other readers and references.

Before the first pin or cancellation tombstone is published, the store adds and
syncs `content_pins=1` to its existing inode-bound directory attribute. The
pre-extension strict schema rejects this field, preventing older binaries from
silently ignoring version references. New readers accept that monotonic upgrade
without changing path, parent, directory or quota identities. A missing or
unknown feature marker refuses pin validation and GC. It is never automatically
removed after pins close; those version identities must remain spent.

The private root-authenticated manager calls are `rootfs_pin`,
`rootfs_pin_inspect` and `rootfs_pin_close`, each carrying the exact `pin` object.
They allocate no VM and grant no guest launch authority. Closing a never-created
key records a permanent cancellation tombstone, even if the original content
has since been collected. The original manifest remains necessary to validate
that closure. Changed, missing or unconfirmed metadata is preserved rather than
treated as a successful release.

The later public catalog must atomically reserve source usage before dispatch,
publish Ready only after a matching verified Held response, close new allocation
before retirement, and transfer each accepted instance to its own acknowledged
boot reference. Those control-plane operations are not supplied by this module.
Public snapshot deletion is not yet aware of catalog reservations.

The [containerd lease contract](https://github.com/containerd/containerd/blob/610f299141ffb824cca52525f57a581cb8d637fd/docs/garbage-collection.md)
requires callers to retain references to content needed by future operations
and manage their lifetime. Its short-lived convenience lease is not the lifetime
of a published GoldenHoop version; this design uses explicit permanent closure.

Local tests use real files, descriptor leases and killed metadata writers with
synthetic guest/inspector inputs. They are not guest validation. The targeted
`template-pins` workflow requires actual prepared content, two fresh independent
guests after source/image collection, held/closed references across manager and
worker SIGKILL at full capacity, original-content GC and positive owner cleanup.
