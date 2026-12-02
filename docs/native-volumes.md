# Private native volume backing store

`goldenhoop_firecracker::volumes::NativeVolumeStore` implements the protected
native data-file and undispatched lease prerequisite. It uses the accepted
trusted formatter parent. The current store format has no VMM alias dispatch,
guest drive/mount, volume snapshot/restore, public volume interface or advertised
volume capability. Actual provider acceptance is a separate gate from local
software checks. Complete M4-M6 remains required by [roadmap.md](roadmap.md).

The administrator initializes an absent absolute store beneath root-owned,
non-writable local persistent filesystem ancestry. A pre-existing or partially
initialized root is preserved. Root, parent, permanent quota inode and 256
pre-created metadata shards bind their original device/inode/birth identities
and typed extended attributes. A missing or substituted original mutex is never
recreated. Metadata files remain root-owned 0600 beneath 0700 directories.

Each original managed request reserves count and logical data-file capacity
before a formatter effect. The permanent header survives process death and
continues to charge quota even when the initial record is unconfirmed. Closed
volume and attachment history retains the original request identities. New
closure claims enforce the same full request and bounded history; an existing
original request can still close when that history is full. This
capacity reservation covers backing file lengths; filesystem metadata, historical
records and isolated formatter scratch space require separate host headroom.
New creates must match the configured profile and bounds. Retired profiles and
changed builder policy do not invalidate an already ready original data inode.

Creation uses an unnamed empty inode. Its full original disk/request/store receipt
is attached and the receipt is durably journaled before that inode acquires its
fixed name. The permanent volume mutex is held across formatting and publication.
The accepted parent returns a non-deserializable verified descriptor only after
its original effects and physical processes/cgroups have been collected. The
native provider persists the exact initial manifest/reference, independently
rechecks the original file and initial bytes, then syncs its root:10000/0660
backing and acknowledges Ready. No writable descriptor or alias is exported by
this store format.

The reference binds original installation, volume, generation, creation, request,
filesystem UUID and native backing identity. Its initial manifest checksum is
format lineage. Future workload data is mutable: observing Ready reopens and
checks the original root-owned inode, receipt, group, mode and exact extent rather
than requiring current bytes to match the initial empty filesystem. A same-byte
replacement inode cannot substitute for the original. Root-only saved records
are historical state; the typed provider ACK is constructed only after those
fresh native observations.

Every original request dispatches formatting at most once. An exact ready retry
reobserves its original backing. Other spent requests require reconciliation or
collection; they never start a new formatter. Recovery holds the permanent mutex
and reloads the mutable record after acquiring it. Unfinished producers require
their original same-host boot/PID-namespace identity to be current or positively
absent. A changed context remains unconfirmed. Ready volumes are independent of
that former producer context. An interrupted publication rechecks the original
initial bytes across partial group/mode changes before acknowledging Ready.

Attachment operations in format1 only reserve/close metadata and return explicit
`dispatched: false` status. A writer excludes all other live reservations; shared
readers require different targets, and each target mount name remains exclusive
across volumes. Closure before reservation is permanent. A closing volume rejects
new leases and retains its capacity while an original lease remains open. The
store format must be upgraded before a later implementation can expose VMM
aliases, so an older collector cannot silently ignore that new authority.

Collection first permanently closes admission, settles original formatter
effects and checks all leases. It unlinks only the receipt-matched original
inode, syncs the directory, observes its held descriptor's zero link count and
confirms named absence before releasing capacity. Repeated collection requires
continued absence; it preserves a newly appearing file. No public success or
completed cleanup is inferred from an API timeout, phase string, EOF or process
launch. Unknown files and unresolved effects retain their original identities.

The root-only [Rust conformance harness](../crates/firecracker/examples/native_volumes.rs)
and [actual runsc contract](../tests/native_volume_contract.py) exercise native
files/quota/undispatched leases, original process death, real lost create ACKs,
mutable backing identity, wrong tools and positive original collection. They do
not claim a guest mount, actual workload volume write, KVM drive or volume snapshot.
The separate [workflow](../.github/workflows/native-volumes.yml) binds the exact
source, native harness and isolated formatter and retains original raw evidence.

The prior [OpenSandbox/Firecracker comparison](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-managed-volume-upstream-review.json)
keeps volume/mount identities and caller-owned block files separate from rootfs
snapshots. The new Linux unlink diagnostic records a fixture assumption that
failed against real kernel semantics; its correction preserves the native
collection guard. Local root filesystem/lease fixtures use synthetic formatter
observations explicitly, so their success alone grants no actual formatter or
KVM acceptance.

[Final frozen validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-final-validation.json) passes
444 Windows Rust/43 SDK and374 GNU component cases on502 matching product inputs.
All16 native cases, original metadata process fault cases, workspace format,
strict all-target lint and unchanged public/SQL schemas pass. Both exact owned
check images are collected; useful caches remain. Earlier passing and failed
snapshots remain immutable. Full source CI and the separate actual provider
contract remain required before component acceptance.

[Original full CI46271846062](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-ci-46271846062.json) at98b7665 passes
1131 Rust/86 SDK checks, strict all-target lint, format and
static guest ABI/musl checks on502 Git-exact product inputs. The
[accepted scope](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-software-acceptance.json) is private
software only. Actual native provider and KVM drive/mount acceptance are separate.

[Original actual gate46272720630](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-46272720630-archive.json)
passes all10 groups on482 Git-exact inputs with seven product-collected native
backings and complete original provider/host/fixture/image collection. The
[component acceptance](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-actual-acceptance.json) accepts
the private file/quota/undispatched lease and runsc formatting contract only.
Named VMM aliases, actual KVM drives, guest mounts and workload volume writes,
independent volume snapshots/restores and public interfaces remain required.
