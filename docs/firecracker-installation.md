# Native Firecracker installation

Manage the native supervisor with the template
`packaging/systemd/goldenhoop-firecracker@.service`. The instance name is
the installation UUID in the native configuration. Use a root-owned
`/etc/goldenhoop/<uuid>/firecracker.json`, the pinned Firecracker manager
binary at `/usr/local/libexec/goldenhoop-firecracker`, and a new private
native data root. The native workload still requires its configured KVM,
jailer, guest and volume prerequisites. This service setup requires the
system systemd manager (v254 or newer), cgroup v2, and root access to the
system manager's descriptor table in `/proc/1/fd`. Enable the instance under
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

For explicit retirement, first stop the worker from sending new requests.
Leave the installed unit enabled so systemd retains its descriptor while
the manager drains. With `installation` set to the config's UUID:

```sh
unit="goldenhoop-firecracker@${installation}.service"
config="/etc/goldenhoop/${installation}/firecracker.json"
sudo systemctl stop "$unit"
sudo /usr/local/libexec/goldenhoop-firecracker request-retirement --config "$config"
sudo systemctl start "$unit"
sudo systemctl show "$unit" -p ActiveState -p MainPID -p NFileDescriptorStore -p Result
```

The request requires the stopped original installation, its exact config,
and a durable `drained` receipt. It does not release anything. On start,
the same systemd unit joins its original namespace and rechecks all native
cleanup. If the check passes, it records `release_pending` before using
[systemd's named descriptor removal](https://www.freedesktop.org/software/systemd/man/256/sd_pid_notify_with_fds.html#FDSTOREREMOVE=1).
A fresh invocation then checks that PID 1 no longer holds the original
descriptor and commits `retired`. Confirm that phase in
`installation-mount-namespace.json` and confirm the unit is inactive with
zero stored descriptors before disabling it. An accepted `systemctl start`
only starts this verification, and does not confirm retirement.

A refused recheck preserves the original descriptor. Inspect that unit's
journal and reconcile the original resource before restarting the unit to
retry the same request. Do not clear the descriptor store to bypass the
check. A retired installation cannot reopen its native data root for
work. Its ownership record and retained data stay in place.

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
that mount is gone. The [explicit retirement fixture](evidence/m6-explicit-namespace-retirement-kind.json)
also exercises a mount that appears after drain and observes actual
descriptor release after the same request is retried. These fixtures ran
without KVM workloads. The installed volume-bearing KVM case, upgrade
and the full M6 release gate remain required.
