# Native Firecracker installation

[简体中文](firecracker-installation.zh-CN.md)

Use this guide to install the supervisor for the `local-firecracker`
profile. The supervisor manages native microVMs on one Linux host. A
GoldenHoop API and worker on that host expose the profile to clients.

## Prerequisites

- Linux x86-64 with an accessible `/dev/kvm`, cgroup v2, systemd 254 or
  newer, and root access to the system manager's descriptor table
  (`/proc/1/fd`).
- A matching Firecracker binary and jailer, a guest kernel, and an ext4
  root disk built with the matching GoldenHoop guest init and agent.
  See the [tested Firecracker and kernel pins](https://github.com/mark0-cn/GoldenHoop/blob/main/images/microvm/upstream.json).
- A private native data directory for this installation and a private
  SQLite database that the GoldenHoop API and worker share.

## Install and configure

1. [Verify and extract the Linux bundle](kubernetes-installation.md#verify-the-release-bundle).
   The Kubernetes archive also ships the standalone supervisor, guest
   build recipe, image tool, and static guest init and agent. No Kubernetes
   cluster is needed for this profile.
2. Install `bin/goldenhoop-firecracker` at
   `/usr/local/libexec/goldenhoop-firecracker` and
   `config/firecracker-instance.service` at
   `/etc/systemd/system/goldenhoop-firecracker@.service`.
3. Use the bundled `bin/goldenhoopd` to start the API on the chosen
   SQLite database and configure the
   [API token and loopback address](https://github.com/mark0-cn/GoldenHoop/blob/main/docs/control.md).
   Read `installation_id` from authenticated `GET /healthz`. Use that UUID
   as the instance name and `installation_id` in the root-owned
   `/etc/goldenhoop/<uuid>/firecracker.json`. Set `data_root` to a new
   private directory. Pin `supervisor` and the `artifacts` entries
   (`firecracker`, `jailer`, `kernel`, `rootfs`) by absolute path, size,
   and SHA-256. Set `image` to `sha256:` followed by the root disk's digest,
   and set `max_resources` and `max_ttl_seconds` for your host.
4. Reload systemd, enable the `goldenhoop-firecracker@<uuid>.service`
   instance under `multi-user.target`, and start it. Use an enabled unit
   so systemd keeps the instance referenced across a planned stop.
   Start the GoldenHoop worker on the same database with
   `--runtime firecracker` and `--firecracker-config` pointing to the
   same JSON file.

## Verify the installation

Point the [CLI](https://github.com/mark0-cn/GoldenHoop/blob/main/docs/clients.md#cli)
at the API endpoint with a token authorized to manage test sandboxes.

1. Authenticated `GET /healthz` responds with the expected installation
   UUID and `worker_ready: true`.
2. `goldenhoop profiles` lists `local-firecracker` with
   `availability: available`. An active systemd unit alone does not confirm
   that the native manager has recovered or that the worker probe passed.
3. Create a test sandbox on `local-firecracker` using the configured
   `image` value and limits within the configured bounds. Run a simple
   command included in the guest and check its exit status and output.
   Delete the sandbox even if the command fails. Confirm `state: terminated`
   and `cleanup: complete` in `goldenhoop get`.

## Troubleshoot

- **The profile is unavailable:** Check the profile's `reason`, the worker
  log and the instance journal. Check access to KVM, the installation UUID,
  and the paths and digests in the original configuration.
- **The manager will not resume or cleanup is incomplete:** Keep the
  original data root, configuration, and systemd descriptor store in
  place. Reconcile the original installation before changing the profile
  or starting a replacement. See [how the installed supervisor recovers](#how-the-installed-supervisor-recovers).

## Retire an installation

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
retry the same request. If systemd reports `start-limit-hit` during planned
maintenance, wait for the interval or [reset this unit's start counter](https://www.freedesktop.org/software/systemd/man/latest/systemctl.html#reset-failed%20%5BPATTERN%E2%80%A6%5D).
Before retrying, confirm that the unit has no main process and still holds
the original descriptor. Keep the descriptor store intact. A retired
installation cannot reopen its native data root for work. Its ownership
record and retained data stay in place.

## Size storage for snapshots and recovery

For large artifacts on one filesystem supporting `FICLONE`, image preparation, snapshot storage and recovery can clone data extents into independent files. Writes allocate private changed blocks. Across filesystems or without reflink support, the verified streaming copy preserves zero ranges as sparse holes. Both paths check length and SHA-256.

Firecracker uses a private file mapping to fault in guest RAM on demand. Verification still runs before resuming the guest. Collect the source before restoring. The original continuation remains single-use. Administrators may first [create independent copies](public-snapshot-restoration.md#create-independent-memory-copies). Budgets use logical sizes, so allow space for later writes even when the initial physical footprint is small.

## Plan a dedicated desktop restart or handoff

Use the matching installer’s desktop management menu, or
`sudo goldenhoop-desktop prepare-restart`. First hibernate desktops, collect
remaining sandboxes and finish pending operations. Wait for the manager’s
`drained` receipt before reboot. After boot, check the original installation
ID, worker and profiles with `sudo goldenhoop-desktop doctor`, then resume
the original workspace. Interrupted shutdown without a confirmed drain
requires reconciliation in its original context.

For planned handoff choose the destination machine ID before stopping
the source. Use `prepare-handoff --target-machine-id ID` and move the original
installation storage exclusively, including the API database, private state,
configuration and systemd services. Both machines must retain the same device
and inode identities for the mounted store, unit path, CPU fingerprint,
kernel release, supervisor and guest artifact hashes. The destination checks
the exact journals, object digests, source release and systemd descriptor
before admitting a new generation. This procedure supports the dedicated
desktop configuration without native volumes or a pending supervisor change.

While the installation is drained, use the installer’s S3 archive action
with the snapshot UUID, bucket and HTTPS endpoint. The host AWS CLI uses
administrator credentials. The bucket must support AES256 server-side encryption.
The command uploads all three checkpoint objects and verifies each by readback.

Compare `storage.memory.raw_bytes` and `storage.memory.stored_bytes` in the
receipt to see how much space the RAM archive saved. The same fields under
`storage.disk` cover the disk. For objects of at least 1 MiB, the tool can skip
zero blocks, reference earlier identical blocks in that object, and encode
just the changed 4 KiB pages between adjacent blocks. It uses the compressed
format when the whole object saves at least 5% and staging has enough space.
Each archive is self-contained. Keep this version of the tool to read it.

To replace a missing object, fetch the same checkpoint and start the service
with the repair action. Fetch also accepts older raw objects. It checks
each packed block, the archive checksum, and the original byte count and
SHA-256 before staging a recovery. Reserve twice the combined original size
of all three objects. After a failed transfer, retry with the same capture ID.
The retained metadata supplies the trusted hashes and
the single-use restoration claim. Existing files with changed identities
need operator reconciliation.

## Upgrade the installed supervisor

This procedure replaces the manager executable after a confirmed drain
on the same host and boot. It keeps the data root, volume store, image
and VM artifacts, policy, and systemd unit. It does not move live guests
or Firecracker snapshots; Firecracker tracks
[guest disk consistency separately from VM snapshot compatibility](https://github.com/firecracker-microvm/firecracker/blob/main/docs/snapshotting/versioning.md).

The old and replacement managers still require the exact private agent
and guest-init compatibility identifiers for the pinned guest. A product
version change keeps those identifiers when the contracts are unchanged.
`goldenhoop-agent --version` still reports the agent's release version.

Keep both checksummed versions at separate root-owned executable paths.
Keep the old configuration available and create a root-owned copy that
changes only `supervisor.path`, `supervisor.size` and
`supervisor.sha256` to the verified replacement. Stop worker admissions,
then stop the original enabled unit; the old manager must finish draining
and systemd must retain its one namespace descriptor. With `old_config`,
`candidate_config`, `candidate` and `installation` set to those paths and
the original UUID:

```sh
unit="goldenhoop-firecracker@${installation}.service"
sudo systemctl stop "$unit"
sudo "$candidate" prepare-installed-upgrade --config "$old_config" --candidate-config "$candidate_config"
sudo systemctl show "$unit" -p MainPID -p NFileDescriptorStore
```

Use a systemd drop-in on that same unit to reset `ExecStart` and set it
to the candidate's absolute path, `manage-installed --installation`
with the original UUID, and `--config` with the candidate config path.
Reload systemd and start that unit. It joins the original namespace,
rechecks the VM, mount and lease inventory from the drain, then commits
the candidate configuration and starts with a new manager epoch. Check
the `active` ownership record, its original root and namespace IDs and
new `configuration_sha256`, and the replacement manager's readiness and
executable digest before restarting workers.

The upgrade preserves old collected VM journals. Each history receipt
records the installation, sandbox, generation and exact journal digest
that passed the drain recheck. The replacement can read those original
closed records after committing the upgrade and after restart. A changed
record or a still active generation with a previous supervisor pin does
not qualify. Neither a history receipt nor an uncommitted preparation
permits workload admission.

If activation stops while `supervisor_upgrade` is still recorded and
the phase is `drained`, reconcile the reported cause and restart with
the same candidate and configuration. To abandon the change at that
point, stop the unit, run `sudo "$candidate" cancel-installed-upgrade
--config "$old_config"`, restore the old `ExecStart` on the original unit
and restart it. Once activation commits, backward startup is refused;
replacing the program and changing the configuration alone is not a
supported rollback.

## How the installed supervisor recovers

The first invocation creates a private mount namespace and records the
installation, boot, and data root identities. It hands the namespace
descriptor to systemd's
[file descriptor store](https://www.freedesktop.org/software/systemd/man/256/systemd.service.html#FileDescriptorStorePreserve=)
and exits. A fresh invocation must receive that same descriptor back and
verify private propagation before the installed manager can start. The
manual entry point shares the installation lock and refuses a root owned
by the installed entry point.

Systemd retains the descriptor if the native process is killed or stopped.
The next invocation joins the original namespace to recover its VMs. A
missing or foreign descriptor, changed root, or different boot does not
authorize a replacement namespace. An interrupted first preparation can
be repeated only if the original data root has never admitted work.

On a planned stop the manager settles accepted operations and verifies
the VMs, cgroups, mounts, and attachment leases before recording `drained`
for that namespace and configuration. An unconfirmed resource prevents
the drain receipt; systemd continues to hold the descriptor. The next
start consumes the drain receipt before admitting work.

## Tested configurations

The [dedicated Linux fixture](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m6-installed-mount-namespace-recovery-kind.json)
passed with systemd 257 and an original private kernel mount. It
confirmed the exact mount ID and data after both a hard process kill
and an explicit stop/start. A different service without the descriptor
and a non-namespace descriptor were refused. The fixture observed
unmount and original descriptor release before disposing of its
owned Kind node. The [installed manager's drain fixture](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m6-installed-drain-kind.json) separately
exercises refusal with an actual private mount and durable drain after
that mount is gone. The [explicit retirement fixture](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m6-explicit-namespace-retirement-kind.json)
also exercises a mount that appears after drain and observes actual
descriptor release after the same request is retried. These fixtures ran
without KVM workloads. The [two-version upgrade fixture](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m6-installed-supervisor-upgrade-kind.json)
also runs without KVM and checks the same descriptor, refusal, cancellation
and restart from the intermediate configuration state. The
[release gate](https://github.com/mark0-cn/GoldenHoop/blob/main/docs/development/release.md) requires separate hardware evidence for
installed runtime recovery and populated upgrades.
