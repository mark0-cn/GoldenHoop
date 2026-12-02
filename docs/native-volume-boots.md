# Configured native volume boots

The private native backing store is validated with jailed Firecracker VMs in
an independently held private mount namespace. The [original 14-case KVM
acceptance](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-mount-configured-kvm-acceptance.json) covers configured fresh format-2 volumes,
guest I/O, same-host recovery and physical collection. The remaining M4 and
public volume work is tracked in the milestone roadmap.

An operator may configure `native_volumes` with an existing protected store path
and its exact formatter policy. Opening a driver never initializes or upgrades
that store. Fresh stores use format 2. Legacy format 1 needs the explicit
`native_volumes ... upgrade` maintenance operation after its original producers
and attachment guards have settled. The upgrade preserves store UUID, backing
inodes, mutable data, lineage and original quota mutex. Version 1 remains
ineligible for named publication; a cached old root is fenced by the changed
root binding before further effects.

Named publication requires a private destination mount. The producer checks the
actual destination's propagation before creating an alias journal or claiming
an attachment, and immediately before publication. Linux can turn a sealed
private tree shared when it is moved under a shared destination; the original
[failed KVM run](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-mount-46292839726-archive.json)
observed exactly that transition. The runtime refuses this environment instead
of changing the operator's host mounts or weakening its private-mount checks.

An installation may run inside an independently held private mount namespace.
Its holder must span manager restarts and remain alive until the original VMMs,
mounts, producers and leases have been collected. The hardware fixture uses
`unshare --mount --propagation private` for this explicit environment, verifies
the namespace differs from the original runner, and tests manager recovery and
supervisor death inside it. A synthetic shared destination is tested separately
and must leave no alias or lease and prove physical VM/fixture collection.
This fixture is not a production installation service. The
[installed service](firecracker-installation.md) separately verifies
same-namespace recovery across service-process failure and restart.
Actual volume-bearing KVM recovery with that service and positive
retirement remain M6 requirements. A namespace change never authorizes
collection of an old context.

The root-only `FirecrackerDriver::create_with_volumes` / driver-call operation
accepts existing managed attachment identities. The private manager binds their
canonical order, store, target, backing references, mount names and read/write
modes into the VM request digest. A different volume request cannot reconnect to,
or authorize failure cleanup of, the original VM. Guest readiness progress does
not change that immutable request digest. Each attachment is claimed by one VM
generation; generic lease closure cannot close its live VM-owned claim.

The original VM producer reopens its receipt-bound jail ancestry, prepares the
same UID/GID 10000 and mode 0700 used by the pinned jailer, and builds an anonymous
bounded tmpfs tree. Only empty fixed-name placeholder files are created there;
guest filesystem contents are never mounted on the host. Protected file mounts
retain their original backing inodes, unique kernel mount IDs and attachment
guards. The tree is sealed read-only, nosuid/nodev/noexec and private. Its file
mounts retain their individually requested read/write modes. The alias journal,
guest plan and dispatched lease state are durable before the one original tree
can become `/volumes` in that jail. The unprivileged VMM cannot rename the mount
anchor to replace protected aliases.

Data drives use fixed bounded IDs and paths. The boot plan maps mount names to
actual Firecracker block serials derived from backing `st_dev/st_rdev/st_ino`,
including its 20-byte truncation; root/data serial collisions are refused.
The driver encodes the plan in a compact versioned kernel argument and reserves
room for Firecracker's root and virtio MMIO arguments within its 2,048-byte x86
limit. PID1 also reads the previous base64 JSON format. The durable plan and
guest control report retain the same schema.
Guest PID1 checks generation, original root serial, distinct data serials,
capacity, block read-only state and ext4 UUID before mounting. It refuses dirty
read-only filesystems instead of replaying a journal through a read-only contract.
Writable guests may perform normal journal recovery. PID1 creates and seals
`/workspace/volumes`, mounts each data filesystem nosuid/nodev, and retains mount
descriptors. Its control report is freshly observed and compared before Ready
and subsequent workload dispatch. Recovered managers also recheck original host
mount IDs and lease state; saved reports do not authorize cleanup.

Collection first confirms the original VMM is gone and its cgroup is absent.
An original producer must either be the current collector or be positively gone.
After its own private file/tree descriptors close, the collector verifies each
unique mount ID and performs ordinary unmounts, with positive absence observations
before lease closure. It never uses lazy detach as collection evidence. A
replacement mount is preserved even when it exposes the same backing inode.
Interrupted unmount acknowledgements can reconcile only the original placeholder,
parent mount ID and absent original IDs. A missing VM directory does not bypass
the alias/lease checks or release volume quota. A changed host boot or mount
namespace remains unconfirmed rather than authorizing a different context.

Memory/rootfs capture explicitly refuses these data-volume VMs until coordinated
data-volume snapshots and independent restore lineage are implemented. A crashed
writer may leave journal recovery necessary for its next writable guest; a dirty
read-only boot is refused. Public placement, volume snapshots/restores, combined
M4 and M5-M6 remain required by the unchanged roadmap.

Implementation references: pinned Firecracker
[jailer folder setup](https://github.com/firecracker-microvm/firecracker/blob/eaf83bb718a559d324613d566eaf776b31a62340/src/jailer/src/env.rs#L447-L457),
[virtio block device](https://github.com/firecracker-microvm/firecracker/blob/eaf83bb718a559d324613d566eaf776b31a62340/src/vmm/src/devices/virtio/block/virtio/device.rs),
Linux [fsopen](https://man7.org/linux/man-pages/man2/fsopen.2.html),
[fsmount](https://man7.org/linux/man-pages/man2/fsmount.2.html),
[move_mount](https://man7.org/linux/man-pages/man2/move_mount.2.html), and
[statmount](https://man7.org/linux/man-pages/man2/statmount.2.html). The
[util-linux namespace documentation](https://github.com/util-linux/util-linux/blob/v2.40.2/sys-utils/unshare.1.adoc)
describes private propagation and the difference between a process-held
namespace and a persistently pinned namespace.

[Complete unchanged CI 46287568327](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-mount-ci-46287568327.json) passes 1,153 Rust / 86 SDK tests
on 508 Git-exact inputs, including the original TLS test and musl guest checks.
[Software acceptance](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-mount-software-acceptance.json)
does not establish actual named mounts, KVM/guest data access or full M4.
