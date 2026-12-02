# Managed volumes

Managed volumes are available on a Firecracker installation that passes its
local capability probe. The [public KVM receipt](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m4-public-volume-focused-46371782863-archive.json)
covers prepared-image boot, persistent data, read-only remount and cleanup.
The `volume_snapshot` capability requires a separate local check of capture,
independent restore and cleanup using one VM slot at a time. An installation
with disabled snapshot storage or an incomplete probe retains only its previously established
capabilities. The public KVM test of the new probe and restore is pending.
[Guarded Kubernetes CSI volumes](kubernetes-managed-volumes.md) use the
same public resources when the Worker verifies its CSI provider. That
profile keeps one live holder per volume and has no volume snapshot
capability.

A volume restore reserves an independent target and new volume identities from
the retained snapshot. It preserves the mount names, read-only modes and
capacities; a requester cannot substitute existing volumes. SQLite publishes
the complete import and all original leases in one transaction. The operation
requires the exact guest mounts before it succeeds. After success, the new
volumes are independent; cancellation before boot leaves them owned by the
restore until original collection is observed.

The historical receipts below record the earlier metadata-only steps.

The combined private metadata and [isolated formatter](development/storage.md#artifact-and-volume-ownership) at
4c3389b now have [full CI](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m4-volume-format-ci-46259334400.json) with
1,107 Rust / 86 SDK checks on 489 Git-exact inputs. Its
[acceptance](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m4-volume-format-private-acceptance.json) includes nine
actual development-runc formatter groups, with native volumes still unverified.
The earlier metadata-only validation below remains preserved at its original
source revision.

[Matching frozen checks](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m4-managed-volume-local-validation.json) pass
441 Windows Rust/43 SDK and308 GNU cases on487 product inputs. Eleven new cases
exercise actual SQLite transactions and synthetic provider ACKs. The owned check
image is collected. These results do not establish native volume behavior.
[Windows/Ubuntu CI](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m4-managed-volume-ci-46253024844.json) at f4d14dd
passes1101 Rust/86 SDK checks on those487 Git-exact inputs. The
[accepted scope](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m4-managed-volume-private-acceptance.json) is this
private metadata component on its separate candidate branch.

A volume has permanent installation, volume, generation and creation UUIDs. Its
profile and aligned capacity (4 MiB through16 GiB) are immutable. The complete
request has a versioned fingerprint. One transaction reserves the original IDs,
idempotency key and capacity. Exact retries keep these IDs after quota changes or
collection; changed content conflicts. Both pending and uncertain native effects
retain quota. Provisioning dispatch is spent before effects and never reissued
after restart. Saved metadata cannot be deserialized into a fresh provider ACK.

An attachment binds the full original volume request, protected backing identity,
target UUID, mount component and read-only setting. A future guest implementation
will map that component beneath `/workspace/volumes`; callers supply no host path.
New intents require an unstarted, unexpired matching target. A writer excludes
all other open leases. Readers can share a volume while no writer holds it;
duplicate backing aliases and occupied target mount names are refused. Admission
and single dispatch are committed under `BEGIN IMMEDIATE`, with SQL constraints
as a second fence. Outstanding rows preserve original recovery identities and do
not authorize another creation or attachment.

Deletion closes admission and all attachment intents. An intent never dispatched
can close in the same transaction without claiming a native absence observation.
An uncertain dispatched attachment holds its lease until a fresh provider
observation confirms closure. A late attachment or provisioning ACK can identify
the original effect for collection, but cannot reopen admission. Backing deletion
waits for all original leases to close. Capacity is released only after its own
dispatched collection receives a matching provider observation. Permanent SQL
guards retain original requests, spent dispatches, backing references and closure
receipts. Reads validate hashes, scalar identities and receipt bindings.

Schema27 adds these tables and guards through a forward migration. Published
schema25/26 and all existing no-volume public wire formats remain unchanged.
Lower-schema migration fixtures remove the new tables before reconstructing
their old schema; a dedicated26-to27 reopen preserves the original installation,
sandbox and creation operation.

The [upstream comparison](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m4-managed-volume-upstream-review.json) uses
OpenSandbox's explicit typed volume/mount identities and early backend validation.
Its proposal leaves shared-volume locking outside that API's scope. GoldenHoop
adds durable leases for its owned writable backings. Docker container commit
excludes mounted volume data, and the pinned Firecracker snapshot documentation
leaves backing-disk packaging to the caller. These observations motivate separate
volume snapshot ownership; a rootfs snapshot does not establish that feature.

The pinned Firecracker virtio implementation derives guest block image identity
from the backing file's device/inode metadata and truncates it to the virtio
limit. API `drive_id` does not supply that guest identity. The native integration
must observe the actual block device and reject identity collisions across root
and attached disks. A protected mount boundary at `/workspace/volumes` must also
prevent its unprivileged parent-directory owner from replacing the mount tree.
Regular-file bind aliases into the original jail are an implementation candidate;
their read-only enforcement, supervisor/expiry ownership and positive unmount
collection require actual validation before adoption.

Before public support, the remaining implementation must provide protected owned
backings, exact jailed extra-drive bindings, authenticated guest mount validation,
target creation fencing, writer quiescence, independent verified snapshot copies,
recovery/collection after process death, REST/Rust/Python/CLI contracts and actual
hardware acceptance. Synthetic provider observations in the current tests verify
metadata fencing only.

The separate [isolated data-disk formatter](development/storage.md#artifact-and-volume-ownership) now implements the
fresh ext4 production/inspection prerequisite. Its actual development-runc scope
does not supply a native backing provider or guest mount, and does not enable
public volume/snapshot support.
