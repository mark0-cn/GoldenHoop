# Private detached native mount preparation

The accepted [native backing component](native-volumes.md) owns data inodes,
logical quota and persistent undispatched leases. The next Rust primitive prepares
an opaque detached kernel file mount for an already reserved exact attachment.
It publishes no filesystem name, VMM path, writable descriptor or attach ACK.
It does not yet implement protected named aliases, Firecracker data drives,
guest mounts, volume snapshots/restores or public volume support. Complete M4-M6
remains required by [roadmap.md](roadmap.md).

Preparation reopens the original ready backing under its permanent volume mutex,
validates the complete original attachment/reference, then acquires that
attachment's original lease mutex. An absent, crossed, closed, substituted or
already dispatched lease cannot prepare a mount. The opaque Rust handle retains
the lease guard, has no descriptor export/duplication or serialization interface,
and drops its kernel mount before releasing the guard on ordinary destruction.
The actual recovery test observes the original holder's physical process death
before closing its formerly held lease.

The kernel object is created from the original descriptor with `open_tree` clone
and CLOEXEC flags. `mount_setattr` sets nosuid/nodev/noexec, requests private
propagation and applies read-only protection before any possible future named
exposure. Fresh `statx` unique mount IDs bind the independent object and its host
boot/mount namespace. Legacy reusable mount IDs are refused. This preparation
primitive consequently requires kernel unique mount identity support (Linux6.8+
for that interface); the previously accepted backing/formatter and baseline VM
capabilities do not acquire this additional requirement.

Observation checks the original native inode/birth identity, receipt-bound
reference, ownership, mode, extent, namespace, mount identity and CLOEXEC. Mount
flags come from the public `fstatvfs` ABI. It also attempts a temporary writable
open through its own kernel FD: read-only preparation requires actual EROFS,
while writable preparation requires a matching-inode successful open. It writes
no bytes and returns no such descriptor. Missing host privilege or kernel support
is an explicit unsupported result; no legacy mount or weaker runtime fallback is
used.

Store format1 remains undispatched. Named publication must first upgrade the
persistent store format and fence older collectors, protect the VMM-visible
directory against replacement, bind original target/boot/mount identities and
require positive VMM/alias collection before closing leases. Preparing this
opaque object alone does not satisfy those requirements. Guest device mapping
must additionally check Firecracker's actual bounded device serial and reject
collisions against root and data devices; the fixed guest volume mount boundary
must resist renaming under the workload-owned workspace.

The [Linux interfaces](https://man7.org/linux/man-pages/man2/open_tree.2.html)
support detached descriptor ownership and attachment through move_mount. The
[attribute API](https://man7.org/linux/man-pages/man2/mount_setattr.2.html) applies
restrictions before exposure. [Unique mount identity](https://man7.org/linux/man-pages/man2/statx.2.html)
avoids accidental adoption after mount ID reuse. These primary interfaces guide
the implementation; actual kernel observations are still required for acceptance.

Local software cases distinguish actual privileged preparation from unsupported
refusal. Synthetic ready-format observations in unit fixtures establish no actual
formatter success. The extended [actual contract](../tests/native_volume_contract.py)
has an explicit `--prepare-mounts` mode and a separate
[workflow](../.github/workflows/native-volume-aliases.yml): it requires actual
read-only enforcement, original holder SIGKILL/lease release, writable access
without exported descriptors or data changes, and the ten accepted backing
groups. Actual preparation remains unverified until that original gate passes.

[Original full CI 46277218850](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-alias-ci-46277218850.json) passes all unchanged
Windows/Linux tests (1,133 Rust / 86 SDK), format, strict all-target lint and
static guest checks on 503 Git-exact product inputs. The local TLS timeout
remains historical failure evidence. [Software acceptance](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-alias-software-acceptance.json)
accepts preparation software only; actual privileged preparation is still unverified.

[Original actual gate 46277965282](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-alias-46277965282-archive.json)
passes all 12 groups on 483 Git-exact inputs with actual protected detached
mounts, original holder SIGKILL/lease recovery, seven original product-collected
backings and complete provider/host/fixture/image collection. The
[accepted scope](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-alias-actual-acceptance.json) remains
opaque detached file-mount preparation; no named alias, VMM/guest mount,
workload volume write, snapshot/restore or public volume support is inferred.
Earlier unverified preparation wording records the pre-gate historical state.
