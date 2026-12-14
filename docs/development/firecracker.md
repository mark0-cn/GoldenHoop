# Firecracker lifecycle and recovery

[简体中文](firecracker.zh-CN.md)

Use the [single-host installation](../firecracker-installation.md) or
[Kubernetes Firecracker guide](../kubernetes-firecracker.md) to deploy.
The [native driver](../../crates/firecracker), [guest init](../../crates/guest-init)
and [agent](../../crates/agent) enforce the lifecycle contract.

## Installation and generation identity

An installed service uses a private mount namespace and a durable owner.
A manager restart must recover the original namespace, VM, cgroup, jail
and volume leases. PID or path reuse does not prove ownership. Check the
generation's receipts and current kernel identities before adoption,
signalling or collection. Do not retry uncertain work by starting a second
generation. A crashed or unreachable manager may leave the sandbox unknown
until actual observation.

Retire the namespace only after confirming original VM exit, mount and
lease collection, and descriptor removal. Upgrades that replace the
supervisor require an explicit drain and compatibility check; a working
configuration publication does not prove intact workload data. Use the
[installed upgrade gates](release.md) for changes to this contract.

## Guest authority and capture

Command and session lifetimes are tied to the original guest task scope.
Freeze and quiescence receipts bind the current boot, operation and
generation. A controller must require actual task and filesystem state, and
thaw or collect the original instance on error. Pausing a VMM alone does
not prove guest filesystem consistency or that a captured task can resume.

Capture inputs must match the requested snapshot kind, source and original
started generation. Keep mutable VM state separate from immutable
published content. Recovery of an interrupted capture reconciles the
original job; it cannot capture a replacement VM to settle the old job.
For independent rootfs copies and template references, see [storage](storage.md).

## Memory restoration and collection

Match the supported guest and VMM configuration, immutable content and
captured authority before restoring memory. Public restoration uses the
recorded source identity and requires confirmed collection of that source.
The target has distinct runtime and control identities. An uncertain
acknowledgement is reconciled against the original restore.

The configured continuation probe must actually resume a guest and confirm
collection before the installation advertises `MemorySnapshot`. Use the
[snapshot API](../public-snapshot-api.md) and
[continuation reference](../public-snapshot-restoration.md) for the public
contract.

Verify original VM recovery and eventual collection with real KVM. Unit,
component and private-manager tests do not establish a public or installed
capability. See the [retained stage](verification.md#retained-acceptance-by-milestone)
and the [targeted Firecracker workflows](../../.github/workflows).

### Does a desktop survive the checkpoint?

The `desktop-continuation` check starts a separate `microvm-desktop` guest
and uses two ordinary executions. One owns the X display and an editor with
unsaved text. The other prints a random value held in memory and records
each start on disk. After the source VM is collected, the check reconnects
to the restored executions: it reads and edits the same window, compares the
in-memory value, and checks that the start was recorded only once.

Inspect the job's `firecracker-desktop` artifact for its result, observations
and final cleanup. A successful command-only `memory-public` job does not
test these GUI operations. On an opted-in installation a browser can attach
through the [authenticated desktop gateway](../control.md). The guest has no
NIC: the worker connects to the specific VMM's Unix socket, guest-init checks
the current generation and relays only to the local display. VNC does not
listen on a host TCP port.

The two-cycle desktop case checks three generations of one workspace. It
compares browser input with the live GTK buffer and X11 pointer, races the
Rust and Python clients' hibernate/resume requests, and checks for one new VM
per generation. A link or PNG from a simulated display is not a substitute for
this KVM result. See [SDK usage](../clients.md) for the public calls.
