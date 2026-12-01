# Native Firecracker installation

Manage the native supervisor with the template
`packaging/systemd/goldenhoop-firecracker@.service`. The instance name is
the installation UUID in the native configuration. Use a root-owned
`/etc/goldenhoop/<uuid>/firecracker.json`, the pinned Firecracker manager
binary at `/usr/local/libexec/goldenhoop-firecracker`, and a new private
native data root. The native workload still requires its configured KVM,
jailer, guest and volume prerequisites. This service setup requires the
system systemd manager (v254 or newer). Enable the instance under
`multi-user.target` so the system manager keeps an inactive instance
referenced during a planned service stop. A transient, unreferenced
unit is not a durable deployment.

The first invocation creates the private mount namespace on a separate
thread and records the installation, boot, root inode and original mount
namespace identity. The service hands the descriptor to systemd's
[file descriptor store](https://www.freedesktop.org/software/systemd/man/256/systemd.service.html#FileDescriptorStorePreserve=)
and exits so a fresh invocation must get it back. The notification
barrier orders handoff; a message sent alone proves neither retention nor
native readiness. Only the reissued original mount namespace with
verified private propagation can start the installed manager. The manual
entry point shares the installation lock and refuses a root that already
belongs to the installed entry point.

If the native process is killed, systemd keeps the original descriptor and
the next invocation reenters the same namespace before recovering native
state. A foreign descriptor, a missing active descriptor, changed root,
or different boot does not authorize a new namespace for an existing
installation. An interrupted first preparation may be repeated only
while the original native root has never admitted any work.

On a planned stop, the installed manager settles accepted operations
and verifies underlying VM objects, cgroups, mounts and original
attachment leases before persisting a `drained` receipt in the same
ownership record. The receipt is tied to the original namespace and
configuration. This follows the principle of
[containerd's mount backreferences](https://containerd.io/docs/main/mounts/):
resource references must settle before releasing mount ownership.
An unconfirmed resource leaves the original descriptor held and no
drain receipt. A normal restart consumes the previous receipt before
it starts admitting work.

Use the native manager's readiness and cleanup observations for the
worker and for maintenance. The systemd unit's active state alone does
not prove the manager has recovered its native generations. Ordinary
service stops keep the original namespace held. Do not empty the
systemd descriptor store, migrate an existing data root, or switch
profiles while original native ownership is unsettled.

The [dedicated Linux fixture](evidence/m6-installed-mount-namespace-recovery-kind.json)
passed with systemd 257 and an original private kernel mount. It
confirmed the exact mount ID and data after both a hard process kill
and an explicit stop/start. A different service without the descriptor
and a non-namespace descriptor were refused. The fixture observed
unmount and original descriptor release before disposing of its
owned Kind node. The [installed manager's drain fixture](evidence/m6-installed-drain-kind.json) separately
exercises refusal with an actual private mount and durable drain after
that mount is gone, with no VM workload. Explicit production descriptor
release, the installed volume-bearing KVM case, upgrade and the full
M6 release gate remain required.
