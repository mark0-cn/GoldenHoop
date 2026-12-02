# Progress

Removed 3,847 generated reports, logs, and bundles from the source tree.
The [stage indexes](evidence/README.md) remain, and five reports used by
the stage and release verifiers moved to test fixtures with their bytes
unchanged. All 11 stage and release verifier tests passed in this layout.

The combined M6 stage passed for 9d2fcce and the same commit was
fast-forwarded to main. The verified v0.1.0-alpha.1 prerelease publishes
the accepted Linux single-host and Kubernetes packages, benchmark, and
stage report. GitHub readback confirmed the tag, all nine asset digests,
and the original report from stage run 46698099497. See the release
manifest and coverage notes for the tested profiles.

The `1.0.0` candidate aligns the Rust workspace, Python client and API
schema versions. The [M6 Stage run for `d7b6365`](https://github.com/mark0-cn/GoldenHoop/actions/runs/46766771277)
passed with 51 successful and three intentionally skipped jobs. The
source merge includes a marker that NVIDIA GPU physical acceptance
is pending. A stable release still requires an exact-source M6 attempt
and an independent signed NVIDIA report against that attempt's
Kubernetes archive. The published alpha remains at its accepted source.
Before dispatch, 25 Rust protocol and core tests, 50 Python SDK tests
and six release verifier tests passed. The generated OpenAPI matched
the checked-in schema, and registry dependency entries were unchanged.

The [v1 Kubernetes foundation job](https://github.com/mark0-cn/GoldenHoop/actions/runs/46740334347/job/142995132103)
correctly refused a stale Kata RuntimeClass UID, but its fixture expected
the complete pre-GPU diagnostic. The refusal check now matches the
RuntimeClass and UID context while still requiring a failed invocation
with no rendered manifests. The [focused Kind recheck](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m6-kubernetes-foundation-46740334347-assertion-recheck.json)
used the same packaged operator and passed the installation, stale
identity, scoped authorization, and admission checks with complete
fixture cleanup. Combined M6 acceptance remains required.

The [format 1 volume job](https://github.com/mark0-cn/GoldenHoop/actions/runs/46740334347/job/142975437594)
and the [installed supervisor upgrade](https://github.com/mark0-cn/GoldenHoop/actions/runs/46740334347/job/142995130448)
both stopped when the old binaries rejected the unchanged builder's new
version in its inventory. Keep the image-builder crate version independent
of the release version while its tool source is unchanged. Product
packages remain at `1.0.0`, and inventory, tool hash, and original request
validation are unchanged. The [Linux inventory recheck](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m6-formatter-compatibility-46740334347-recheck.json)
built the old and corrected tool under their respective locked sources;
their emitted volume inventories matched byte for byte. Eighteen Linux
and nine Windows image-builder tests passed. The owned container and
scratch were collected. The actual KVM volume and upgrade gates still
need the corrected candidate's combined M6 run.

The [Linux candidate CI](https://github.com/mark0-cn/GoldenHoop/actions/runs/46751040215/job/143013917012)
found that prepared-image, rootfs, and volume test fixtures still took
their inventory version from the consuming crate. The builder now owns
one version value used by inventory producers, strict validation, and
the cross-crate fixtures. The focused three-crate check passed 213 Linux
and 33 Windows tests, including the 17 previously failing Firecracker
cases. Two dedicated hardware tests remained ignored locally. The
temporary Linux test container was removed.

The installed upgrade keeps the guest and its artifact pins while it
replaces the supervisor. The pinned previous supervisor expects the
original versions in the private agent Ping and guest-init Info
messages. Keep those exact compatibility identifiers separate from
the product version while both wire contracts are unchanged. A built
Linux agent reported `1.0.0` from its CLI and returned the exact original
Ping response over its private Unix socket. Seven protocol tests and
the Linux guest-init, Firecracker, and Kubernetes build checks passed,
including the enabled Kubernetes runtime and node Firecracker targets.
Owned test containers were removed. Actual KVM startup and upgrade
remain part of combined acceptance.

The [installed supervisor upgrade on 71a66bf](https://github.com/mark0-cn/GoldenHoop/actions/runs/46756651252/job/143046894594)
passed with the same run's Kubernetes archive and previous supervisor.
The report ties the packaged binary and guest assets to KVM readback
from the original volume, rejection of the old manager, and collection
of the original mounts and attachment leases.

The [runsc API job](https://github.com/mark0-cn/GoldenHoop/actions/runs/46756651252/job/143033934645)
reached its 25-second create limit after the parent fixture's 15-second
lease expired, before it could set up a paused tree. The case now budgets
time for both creates and the pause, then uses the server's shared expiry
to observe the two original containers while the API is down. This keeps
the operation limit and requires physical collection and durable cleanup.
The [focused runc recheck](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m6-isolated-expiry-fixture-46756651252-runc-recheck.json)
observed both paused containers before expiry and confirmed their absence
less than a second after expiry. The test containers, volumes, and scratch
were absent afterward. The corrected runsc case still needs its stage run.

The Kubernetes operator now includes a server-side NVIDIA admission
check. [Kind v1.36.4](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/kubernetes-nvidia-admission-kind.json)
verified all eight outcomes, including rejection of device changes
before scheduling and absence of dry-run objects. The kind nodes,
volumes, network and scratch were collected. Stable release verification
now requires this receipt from the packaged operator in the same scope
as the signed hardware reports. The release fixture rejects a signed
report whose guard was allowed to request GPU devices.

Stable v1 and later now require signed NVIDIA lab evidence for the
exact M6 candidate archive and attempt. The lab can run both hardware
contracts on a dedicated Linux installation without a GitHub self-hosted
runner. The release workflow verifies the original reports against
the candidate and the trusted lab public key, then seals the report
and signature alongside the archive. Six focused release verifier
tests passed using disposable signing keys and software fixtures,
including rejection of missing, modified, stale, no-device and
wrong-key evidence. No physical GPU report has been issued.

Kubernetes startup now consults the journal before attempting the
full NVIDIA check. A public GPU reservation that has not settled
defers new GPU admission while the worker recovers the original
workload. The PostgreSQL test used actual reservations and verified
that CPU, a private canary, and an unrelated namespace do not trigger
the guard. The Linux targets built, and all eight software tests for
the NVIDIA contracts passed, including the original scheduler receipt
checks and a real Linux child process isolation check. The [recovery
contract](kubernetes-gpu.md#device-exhaustion-and-worker-recovery-receipt)
is ready to run in a dedicated GPU installation; no physical result
was produced.

The candidate GPU checker can now read the original public sandbox's
native binding and its durable collection. The public lifecycle contract
ties those observations, the private hardware check, exact CUDA outputs
and delayed create replay to the candidate archive and running API and
worker binaries. Six focused Linux software tests passed, including a
real local listener ownership check, and the Linux Kubernetes targets
and packaged checker CLI compiled. The public GPU contract has not
been run on hardware.

The Kubernetes candidate packaging workflow now installs and checks
`goldenhoop-kube-nvidia-check` and the GPU guide in the same archive as the
worker. The stage report verifier requires their entries and checksums.
Five focused M6 package and release verifier tests and the changed shell
blocks' syntax checks passed. The next combined stage will build and
verify the actual archive.

The candidate gVisor worker now enables new public GPU allocations only
after an administrator names an approved route and the startup NVIDIA
check succeeds. It does not route commands for a GPU allocation to an
agent bound on another node. Four focused Linux gateway tests passed, as
did the runtime/Firecracker target checks, the Kubernetes-enabled
`goldenhoopd` build check, and Windows Clippy for the Kubernetes crate.
The actual [nvidia-agent image build and CPU packaging check](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/gpu-nvidia-image-cpu-validation.json)
passed for `4c01196` and left no temporary image or container. The local
CPU check is separate from positive NVIDIA acceptance.

An administrator can now run the private
[Kubernetes NVIDIA check](kubernetes-gpu.md) from Linux x86-64. It uses
the authenticated original agent, checks zero devices and the full
requested device set, confirms original Pod removal and workload
termination, and requires a fresh allocation of the same GPU UUIDs on
the same node. Linux tests validated execution receipts and identity
comparisons. A disposable PostgreSQL test terminated the original
session, confirmed it could not commit another reservation, and verified
that the successor found the original intent. The physical NVIDIA
sequence still needs a dedicated hardware run.

The optional Linux NVIDIA guest probe checks device exposure and CUDA
enumeration, writes a sentinel on each requested device, runs a fixed
challenge kernel, checks memory readback and closes the original CUDA
objects before returning a typed receipt. The receipt rejects a different
challenge, count or duplicate device. In an isolated Linux container
without GPUs, the built probe emitted exactly the zero-device receipt;
it refused a one-device request, an out-of-range count and a CUDA device
filter. The build container and scratch were removed. No positive CUDA
computation or live Kubernetes guest run was observed in this check.

The Kubernetes controller now keeps the device count in the immutable
PodAllocation and compares it during durable replay. The guarded gVisor
Pod projects the exact NVIDIA request and limit onto its workload
container, confirms the pinned runtime class and approved node selector,
and refuses a changed resource shape before releasing the scheduling gate.
The init guard never receives devices. On a real Kind API server, a
two-device dry run passed; an over-limit allocation or Pod and a device on
the guard were denied. A CPU-only dry run retained the same pool selector
without requesting devices, and a readback missing the requested devices
failed verification. The dedicated fixture and temporary directories
were collected. The Kubernetes unit tests, Windows workspace Clippy and
the Linux runtime/Firecracker feature build passed. Physical allocation
and compute are still unverified; the released alpha has no GPU profile.

The independent Kubernetes GPU work adds an optional device count to
sandbox requests and durable sandbox records. Without an advertised GPU
profile, admission refuses the request before allocating a sandbox.
Requests that omit the count keep their original representation and
idempotency behavior. The Rust CLI and the Python SDK send the count, and
clients reject a receipt that silently loses it. Windows core tests and a
SQLite reopen/replay test checked admission, immutable identity and count
readback. All 50 Python SDK tests passed, including refusal of a missing
or altered count. This increment does not advertise hardware support.
Windows workspace Clippy and the Linux workspace suite with two test
threads passed. The owned build container and its scratch directory
were collected. These checks did not use an NVIDIA device.

The first combined M6 attempt on `1fdf191` found two distinct Firecracker
failures. The [verified failure receipts](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m6-stage-46677276309-firecracker-failures.json)
bind 635 native and 445 Kubernetes inputs to their original Git blobs.
The packaged native fixture hit systemd's start limit during retirement
with the original mount namespace descriptor still held. It now resets
only its stopped, owned unit before the planned retirement start and
checks that the descriptor is unchanged. The shipped rate limit remains
in force.

A Kubernetes guest reached its deadline while the control worker was
awaiting inspection. The worker treated the missing runtime as a fault
even after the node had collected it. The worker now rechecks the durable
termination intent before classifying that observation. A local test
reproduced the failure on the old logic, then passed with the repair:
unexpected early loss still fails, and deadline collection remains pending
until removal of the original runtime succeeds. All 57 control library
tests passed. [OpenSandbox's pinned expiry handling](https://github.com/opensandbox-group/OpenSandbox/blob/8af823ed83f71209772d334df73626f90dd72496/server/opensandbox_server/services/k8s/batchsandbox_provider.py#L1146-L1166)
likewise gives expiry a distinct terminal reason. GoldenHoop requires its
own confirmed collection. Both repairs require the focused packaged
hardware checks and the same-revision combined acceptance before release.

All six focused jobs on `807ca63` passed. The
[actual KVM upgrade receipt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m6-kvm-upgrade-46670765393-verified.json)
binds 634 Git inputs and seven public volume cases to the original
artifact. It confirms pre-activation rollback, the original backing and
writer journal, readback from a new read-only KVM guest, delayed-request
refusal and complete retirement and fixture cleanup. The targeted job
used source-built programs; M6 still requires the same checks against
the exact packaged archive in the combined stage.

The [Linux release workflow](m6-release-gate.md) now gates publication on
the exact accepted commit on `main`. It obtains the report's original
artifact by ID, rehashes both archives and their Git inputs, and includes
the accepted benchmark and committed notes. Publication uses those files
without rebuilding. Every server asset must match the verified manifest
before the draft becomes public. Local tests exercised the complete
promotion path with fixture archives, rejected crossed attempts and
corrupted attachments, and confirmed exact repeats leave a published
release unchanged. A read-only live check also refused a passing M5 run
which lacked the M6 release assets. No release or tag was created.

The [optimized namespace retest](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m6-release-namespace-462fe7b-kind.json)
passed on `462fe7b`, with 121 source inputs checked against Git. It
observed the same original mount after SIGKILL and stop/start, refused
retirement with a late mount, and released the descriptor only after
drain. Fixture cleanup was complete; this case ran no KVM guest.

The first [actual KVM upgrade](https://github.com/mark0-cn/GoldenHoop/actions/runs/46659753167)
booted the old writer and collected its VM with a clean ext4 backing.
The replacement refused startup while reading the old terminal journals,
whose executable pins were correctly still tied to the old package. The
[verified failure receipt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m6-kvm-upgrade-46659753167-terminal-journals.json)
records 633 source inputs and leaves cleanup unconfirmed. The upgrade
now seals each exact journal only after rechecking physical collection,
mounts, cgroups and volume leases. Only the committed installation record
allows readback of those prior journals under their original artifact pins.
The original journal is not rewritten and authority to start a VM still
requires the current pin. The [two-version software retest](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m6-installed-upgrade-terminal-history-kind.json)
used the real programs and a physically absent terminal fixture. It
kept the original journal, rejected a changed copy at startup, recovered
after restoring the exact journal and released the original descriptor.
Its fixture cleanup was complete. The later actual KVM retest is linked above.

The [runtime capability matrix](runtime-capabilities.md) covers all 19
public capabilities and the six tested Linux runtime profiles, with
required settings, supported deployment probes and links to actual receipts.

The M6 stage now schedules the retained M4/M5 regressions, the single-host
installation, benchmark and populated upgrade, and exact package testing.
One Kubernetes and native archive feeds the four cluster jobs and the two
installed KVM jobs independently. Native volume testing uses that archive's
manager, control and image programs, systemd template and guest programs.
The [release verifier](../tests/m6_stage_report.py) rehashes both archives,
their members and the Git inputs before accepting the runtime and cleanup
receipts. Its failure tests reject a changed member with an updated outer
checksum, previous-attempt retained evidence, a crossed upgrade binary and
an unreleased descriptor. The combined M6 run and publication are still open.

On `1bff0a1`, all six [packaged Kubernetes jobs](https://github.com/mark0-cn/GoldenHoop/actions/runs/46659753176)
passed, including the corrected CSI sidecars, gVisor lifecycle, Kata QEMU
and Firecracker. The [runtime receipt verification](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m6-packaged-kube-46659753176-runtime-verified.json)
rechecks the original report artifacts, source inputs, package identities
and cleanup for the five administrative and workload jobs. It does not
replace verification of the updated M6 archive on the next candidate.

The same candidate's [systemd namespace workflow](https://github.com/mark0-cn/GoldenHoop/actions/runs/46659752966)
retained the original private mount but timed out waiting for a debug
manager to reenter its namespace. The [original receipt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m6-namespace-46659752966-startup-budget.json)
records a long first invocation followed by automatic restart and complete
fixture cleanup. The manager now reads the executable once when the
pinned and running file descriptors have the same identity. Both files
still require hashes when the identities differ, as can happen when a
filesystem remaps IDs (see [runc's overlay note](https://github.com/opencontainers/runc/blob/main/libcontainer/exeseal/overlayfs_linux.go)).
The namespace workflow exercises optimized release executables within the
same readiness budget. Linux all-target compilation passes; actual
release-binary namespace and KVM checks remain separate.

Installed Firecracker supervisors can now be replaced after a confirmed
drain. Only the separately pinned supervisor executable may change; the
original systemd unit must reenter its held namespace and recheck its VM,
mount and lease inventory before making the new configuration active.
The [two-version Kind receipt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m6-installed-supervisor-upgrade-kind.json)
records the same root and namespace, a new manager epoch, refusal with a
late mount or an unprepared configuration, and backward startup refusal.
It exercises both cancellation and resume from a recreated state between
configuration publication and activation, then retires the original
descriptor and collects the fixture. This local case ran no KVM guest.
The new installed upgrade workflow separately requires a real writer and
reader across the version change on the same original backing disk.

The [packaged Kubernetes run on `dc65293`](https://github.com/mark0-cn/GoldenHoop/actions/runs/46653444319)
passed the package, administrative installation, gVisor lifecycle, Kata
QEMU and Firecracker node jobs. Its CSI job stopped before workload
admission: the original node could not resolve the registrar tag after
image import. Following [Kind's platform archive guidance](https://kind.sigs.k8s.io/docs/user/known-issues/#unable-to-kind-load-docker-images),
the CSI fixture now imports each checksummed `linux/amd64` sidecar archive
and verifies its exact image configuration digest and tag in the node's
CRI. The [local Kind receipt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m6-csi-image-archives-kind.json)
records all three imported images, actual kubelet registration and
complete cleanup. Packaged CSI workload acceptance still requires the
same candidate run as the other installed profiles.

On `2873838`, the cloud [package and administrative Kind jobs](https://github.com/mark0-cn/GoldenHoop/actions/runs/46648672065)
passed. The [independent receipt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m6-packaged-foundation-46648672065.json)
rechecks 18 archive files, 12 source inputs, the actual installed
operator digest and complete cleanup. That receipt covers the
administrative foundation; gVisor workload and CSI have separate jobs.

The installed Kata and Firecracker jobs now use the same candidate
archive as gVisor. It carries the static agent, init, guard, and the
guest image recipe and config. Kata installs its CRD and scoped
namespace with the unpacked Operator and applies the packed allocation
schema. Firecracker uses the packed manager, node service and journal,
the scoped roles from the unpacked Operator, and an image built from the
packed guest assets. Its hardware test also reads those asset digests
inside the running VM. No candidate job rebuilds the installed programs.

The [local identity receipt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m6-packaged-native-identities-kind.json)
records 20 Kata and 11 Firecracker objects applied in real Kind
through the package helper, including the restricted node reader.
The [local guest asset receipt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m6-packaged-guest-assets-local.json)
confirms two static Linux executables and checks agent, init and
configuration bytes read back from an image assembled with only the
development bundle. Both fixtures were collected. These two checks
prove administrative installation and image assembly. Actual
Kubernetes workload and KVM acceptance remain separate.

In [the first packaged installation run](https://github.com/mark0-cn/GoldenHoop/actions/runs/46643917326),
the combined build produced its archive, but the installed operator
panicked when it built the Kubernetes TLS client. The
[original failure receipt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m6-packaged-installation-46643917326-rustls-provider.json)
matches ten source hashes and confirms complete Kind cleanup. The
operator now selects its Kubernetes provider at startup as recommended
by the [Rustls application guidance](https://docs.rs/rustls/latest/rustls/crypto/struct.CryptoProvider.html#using-the-per-process-default-cryptoprovider).
The [local retest](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m6-packaged-operator-mixed-provider-kind.json)
uses a Linux operator with both `ring` and `aws-lc-rs` enabled. It
connects over verified TLS and applies both profiles in real Kind,
rejects unrelated Pod writers and incompatible security levels, and
confirms complete fixture collection. This is the local
administrative scope; packaged workload evidence remains separate.

The [Kubernetes installation workflow](kubernetes-installation.md)
now builds the archive once and hands it to three independent cases:
the administrative foundation and the gVisor lifecycle and CSI
contracts. The runtime tests install the unpacked binaries, render the
scope and CRD with the installed operator, obtain the scoped accounts
and apply the archived PostgreSQL journals. The receipts check the
installed bytes against the original archive. The installer selects
Baseline only for a configured supervisor and requires Restricted
otherwise; its Pod admission rejects unrelated writers even if they
are authorized by RBAC. The Linux Kubernetes library passes 11 tests;
four cases require their own fixtures. Windows strict lint and
workflow syntax checks also pass. Packaged gVisor, Kata and Firecracker
runtime outcomes remain distinct.

The [M5 stage acceptance run](https://github.com/mark0-cn/GoldenHoop/actions/runs/46636319506)
passed on `eb8588d` and that exact commit was fast-forwarded to `main`.
The [independent archive](../tests/fixtures/milestone-receipts/m5-stage-46636319506-verified.json)
rechecks 38 original artifact ZIPs, 91 retained reports and the five
Kubernetes reports from the same run and attempt. The two conditional
workflow variants skipped by design are not required evidence. M6 now
builds on this tested baseline and retains its own installation gates.

The [Kubernetes installation foundation](kubernetes-installation.md)
now renders one scoped manifest from a verified live cluster context.
It pins the original namespace, RuntimeClasses and optional CSI
objects for PodAllocation, or the registered Node identities for
Firecracker. The [real Kind receipt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m6-kubernetes-installation-foundation-kind.json)
records stable identities after a repeat apply, denial of an ungated
Pod preview, and positive and negative authorization using the real
scoped accounts. It records complete fixture cleanup. The candidate
package workflow repeats this test with the unpacked Linux bundle.
Linux checks with the runtime features pass, including 11 library
tests; seven fixture-dependent library cases remain on their real
backend gates. The same feature selection passes strict Windows lint.
Actual workload startup and storage provisioning through that bundle
remain separate acceptance cases.

The [installed version-change workflow](single-host-upgrade.md#version-change-acceptance)
passed [run 46639697702](https://github.com/mark0-cn/GoldenHoop/actions/runs/46639697702)
using the accepted M4 source and candidate `07e80e7` on the same
Linux host. The [verified receipt](../tests/fixtures/milestone-receipts/m6-installed-sqlite-version-upgrade-46639697702.json)
matches ten source files and all eight packaged files. The installed
gVisor configuration and original artifact survived a schema 29 to 31
upgrade with a rollback before new admissions, then a second upgrade.
The new service refused the delayed command, reobserved the old
idempotent request without allocating, and collected the original and
new resources. The source versions share a prerelease version string;
this evidence does not substitute for a published release pair or a
native volume data upgrade.

The Linux [offline SQLite upgrade preflight](single-host-upgrade.md)
now verifies a private migrated copy and publishes a hashed source
backup and receipt. The [local run](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m6-offline-sqlite-29-to-31-local.json)
uses the pinned M4 schema and preserves exact sandbox, operation,
idempotency, artifact and volume rows while advancing 29 to 31. It
refuses an active original worker, an actual WAL, a mismatched source
and live sandboxes. A conflicting schema step fails without modifying
the original or publishing output. The [first mode failure](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m6-offline-sqlite-preflight-file-mode-failed.json)
exposed the Rust tempfile library's default directory mode; the tool
now creates its scratch directory with mode 0700. The
[dedicated cloud check](https://github.com/mark0-cn/GoldenHoop/actions/runs/46637661742)
passed all nine cases. Its [verified receipt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m6-offline-sqlite-upgrade-46637661742.json)
records interruption after the real migration and before publication:
the original remained unchanged, the target remained absent, the
owned partial was collected, and the same target then succeeded.

The [installed Linux package and benchmark run](https://github.com/mark0-cn/GoldenHoop/actions/runs/46633913057)
passed on `03c8fc1`. The [functional receipt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m6-installed-gvisor-46633913057.json)
matches 12 inputs and proves real gVisor command execution, API/worker
restart with the original sandbox and artifact, denial of the disabled
runtime, API Docker socket isolation and original resource collection.
The [package check](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m6-installed-gvisor-package-46633913057.json)
independently verifies the archive and all eight installed file digests.
The [raw benchmark](../tests/fixtures/milestone-receipts/m6-installed-gvisor-benchmark-46633913057.json)
records 20/20 serial and 20/20 four-client attempts, with every original
container collected. On that runner, with the image preloaded, measured
agent readiness p50 was 286.870 ms serial and 325.110 ms at four clients.

The [installed KVM volume workflow](https://github.com/mark0-cn/GoldenHoop/actions/runs/46630393142)
passed on `85761d5`. Its [receipt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m6-installed-native-volumes-46630393142.json)
matches 630 source hashes. The installed manager recovered the original
VM and unchanged mount identities, continued guest I/O, and refused
retirement while a volume workload was live. The run verifies original
mount and lease closure, descriptor absence, service removal and complete
fixture cleanup. This is the installed volume scope, separate from the
full release and upgrade gates.

The [first Linux package workload run](https://github.com/mark0-cn/GoldenHoop/actions/runs/46629445432)
returned an unlabelled assertion failure. The [receipt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m6-installed-gvisor-46629445432-failed.json)
verifies ten input hashes and service-fixture cleanup, but the separate
runner teardown did not confirm Docker's original runtime list. A local
[installed socket preflight](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m6-single-host-api-socket-mount-kind.json)
showed that systemd preserves the socket type on an inaccessible inode.
The same unprivileged user could connect outside the service namespace
and was denied inside it. The fixture now checks inode identity and
actual connection refusal and records assertion locations. The runner
reloads Docker with an explicit copy of its original runtime mapping,
waits for engine readback, and restores the original config bytes.

The [installed lifecycle benchmark](lifecycle-benchmark.md) now records
raw serial and concurrent attempts against the same candidate package.
It measures API acknowledgement, verified guest I/O, command completion
and original-container collection separately. The exact Docker metric
readback and original container collection also passed in the local
resource observer check.

The Linux host candidate packages `goldenhoopd`, the CLI, and separate
systemd units for the unprivileged API and the gVisor Docker worker.
The [local installed API receipt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m6-single-host-systemd-api-kind.json)
confirms systemd readiness, non-root execution, private credential
authentication, SQLite reuse after restart, and complete fixture cleanup.
The dedicated [installation workflow](../.github/workflows/single-host-install.yml)
checks the packaged worker on a fresh Linux runner, including original
sandbox and artifact recovery and collection. That workload check is
separate from the local API result.

The [third installed KVM attempt](https://github.com/mark0-cn/GoldenHoop/actions/runs/46628396332)
passed the early host namespace and checkout check. Its verified [failure
receipt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m6-installed-native-volumes-46628396332-expired-asset.json)
matches 629 source hashes and shows that an expired signed GitHub redirect
stopped the attempt before boot, with complete fixture cleanup. The
installed harness now uses the same bounded public URL revalidation and
pinned digest and length checks as the successful M5 template run.

The [second installed KVM attempt](https://github.com/mark0-cn/GoldenHoop/actions/runs/46625519172)
failed before launching the Python fixture because `nsenter` had reset
its working directory to `/`. The runner now selects the checkout inside
the system manager's mount namespace and supplies the fixture's absolute
path. An early check verifies both before the expensive KVM builds. This
attempt produced no runtime or collection receipt.

The [first installed KVM attempt](https://github.com/mark0-cn/GoldenHoop/actions/runs/46620735444)
stopped before a VM boot. The [failure receipt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m6-installed-native-volumes-46620735444-failed.json)
matches 629 source hashes and reports unconfirmed cleanup. Its temporary
staging tmpfs was mounted after the test harness entered a different
namespace from systemd, so the manager correctly rejected it. The
installed gate now prepares its owned, bounded private staging mount in
the systemd host namespace before starting the service. The harness
compares the original staging device, inode and capacity through the
manager after each start. The retained manual runtime scope still uses
its own private namespace. A failed startup can unload only an owned
fixture unit after observing that no native workload was admitted and
no VM, manager socket or cgroup remains.

The [cloud retirement rerun](https://github.com/mark0-cn/GoldenHoop/actions/runs/46621955391)
passed on `7bca190`. Its [receipt](../tests/fixtures/milestone-receipts/m6-explicit-namespace-retirement-46621955391.json)
matches 120 source hashes and confirms that the cloud copy carried UID
and GID 1001 until the fixture installed it as root with mode 0500. A
[local rerun on the same source](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m6-explicit-namespace-retirement-fixture-owner-kind.json)
also passed, including the late mount refusal, original descriptor
release and complete cleanup. The installed KVM volume scope remains a
separate hardware gate.

The cloud namespace fixture reached the real manager after the ordinary
namespace recovery checks, but its copied binary failed the Rust artifact
ownership validation. The [source verified receipt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m6-explicit-namespace-retirement-ci-trusted-artifact-failed.json)
records the rejection and complete cleanup. The fixture now establishes
and records the copied binary's root ownership and private mode before
starting the manager. No runtime ownership check was relaxed.

The installed hardware fixture reuses the real public native-volume
workload and deploys an owned instance of the shipped systemd unit. It
requires the original KVM VM and each actual kernel mount ID to survive
manager SIGKILL before repeating the original guest I/O. It also checks
that a live volume refuses retirement. After guest and volume deletion it
reads the original alias and lease records and kernel mount table while
the descriptor is still held, then verifies actual descriptor release.
This separated `installed` scope is ready for the real KVM runner; its
hardware result is still pending.

Explicit installed Firecracker retirement is implemented. A request
requires the original stopped installation, configuration and drain
receipt. The same systemd service checks the actual original VM, mount
and volume inventory again before requesting removal of its original
descriptor. A fresh invocation must observe that PID 1 no longer holds
it before writing `retired`. The terminal record prevents reopening the
installation for work, and its retained data is preserved.

The [real systemd retirement receipt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m6-explicit-namespace-retirement-kind.json)
matched 120 source hashes and both executable hashes. It rejected a
running manager, changed configuration and a mount added after the
drain. That mount and the original descriptor remained present on
refusal. After unmount and retry, both systemd's stored descriptor count
and independent PID 1 fd inspection confirmed release. A subsequent
start and the manual manager could not reopen the retired root. The
fixture node, network, volumes and scratch directory were removed.
Linux all-targets checking and focused native VM/lease tests passed.
The independent hardware case with a volume-bearing VM remains required.

The installed Firecracker manager now waits for accepted work to settle
before attempting to mark a planned stop drained. Its final proof reads
the original VM journals and physical paths, the kernel mount and
cgroup lists, and the native alias and attachment records, including
older VM generations. A live or unconfirmed resource refuses the receipt.
Systemd keeps holding the original descriptor; a normal restart removes
the old drain receipt before native admission.

The [actual installed manager receipt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m6-installed-drain-kind.json)
matched 118 source hashes and both Linux executable hashes. With systemd
257, a private mount at the VM directory blocked a drain receipt and
kept the original namespace held. The same mount survived restart. Its
unmount allowed a clean `drained` record, and the next ordinary startup
consumed it before serving. The independent native store test rejected
an open attachment lease and accepted its matching closed record.
The disposable node, network, volumes and temporary directory were
collected. Earlier fixture-only failures were retained: Docker could
not copy through `/run` and a probe tmpfs needed the same private mode
as the VM directory. No KVM workload ran in this fixture.

The M6 branch adds a systemd unit and a native mount namespace owner.
First startup commits the exact original namespace identity and asks
systemd to retain the descriptor. A second invocation must receive and
join the original scope before the real manager can start. Manual
startup shares the installation lock and refuses an installed root.
First preparation admits only verified native metadata coordination
files, and a missing active descriptor never authorizes a replacement.

The [actual systemd and kernel fixture](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m6-installed-mount-namespace-recovery-kind.json)
confirmed the same namespace, private mount ID and original content
after SIGKILL and explicit stop/start, with a new service PID on each
recovery. It refused a missing descriptor and a foreign ordinary file.
The test unmounted its probe and confirmed the original descriptor,
cluster, owned volumes, network and temporary files were collected.
Linux all-targets checking and the native metadata ownership test
passed, as did formatting and strict portable Clippy.
This verifies namespace ownership only. The installed volume-bearing
KVM contract, retirement and the [remaining M6 gate](m6-release-gate.md)
are still open.

The [focused Firecracker continuation run](https://github.com/mark0-cn/GoldenHoop/actions/runs/46631413679)
passed 70 cases on `45b9182`. Its [receipt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-firecracker-continuation-46631413679.json)
verifies 668 source hashes, retained disk and RAM, continuation in a new
VMM of the same captured execution, and confirmed collection. The cloud
disk read passed directly; the journal-only branch was verified separately
on an actual ext4 filesystem. Every failed leaf from the prior combined
gate now has a passing focused recheck. The combined M5 gate is still
required on the candidate commit.

The [focused Jupyter run](https://github.com/mark0-cn/GoldenHoop/actions/runs/46631420224)
passed on `45b9182` with real runc and gVisor kernels. Both
[receipts](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-jupyter-kernel-focused-46631420224.json) match 11
source hashes, verify authenticated replies, stateful output and the
expected exception, and confirm process, file and fixture collection.
The [focused Firecracker task run](https://github.com/mark0-cn/GoldenHoop/actions/runs/46631408499)
passed 18 cases on the same commit. Its [receipt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-firecracker-agent-tasks-46631408499.json)
matches 651 inputs. It records independent cancellation and timeout,
continued operation of the original guest/task across manager recovery,
and collection of all original tasks and their descendants.

The [Kata public rerun](https://github.com/mark0-cn/GoldenHoop/actions/runs/46627875871)
passed on `d8a39e9`. Its [receipt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-kata-public-46627875871.json)
matches 622 source hashes and includes same-VM takeover, original VM and
network collection, and absence of the original databases and Kind resources.

The [retained runtime failure receipts](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-retained-runtime-46624219506-failures.json)
separate three more failures from that stage. The task fixture allowed only
three seconds to start both processes and read their identities. It now
allows twelve seconds for those observations, still requires an actual
timeout, and checks the original process and group collection. The
checkpoint fixture had already verified three published objects; the
remaining offline file check was ambiguous. A local ext4 experiment
confirmed that a directly invisible committed file became readable after
journal-only replay. The fixture now permits that read on an independent
copy, verifies the original digest, removes the copy, and still restores
from the untouched original. The runc Jupyter report gave only an elapsed
error; the real-kernel fixture now identifies the exact failed phase and
can run alone across runc and gVisor. No required stage gate was waived.

The [third combined M5 run](https://github.com/mark0-cn/GoldenHoop/actions/runs/46624219506)
reached the Kata public fixture's teardown. The engine still listed the
PostgreSQL container immediately after its stop acknowledgement. The
[failure receipt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-kata-public-46624219506-failed.json)
matches 622 source fingerprints and confirms the original Kata VM and
owned Kind resources were collected; PostgreSQL absence was unconfirmed.
The fixture now binds the full ID returned on creation and waits for
engine readback that the exact container has disappeared. A different
container or a timed out removal still fails. Both running and already
stopped paths passed with real PostgreSQL containers. Kata also keeps
public workload observations if a later teardown check fails.

The [focused template allocation run](https://github.com/mark0-cn/GoldenHoop/actions/runs/46621536718)
passed 19 real KVM cases on `7b96e76`. Its [receipt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-template-allocation-46621536718.json)
matches 667 source fingerprints, confirms the guest and its verified
runtime capabilities, and records complete collection. The combined M5
gate is still required on the candidate before merge.

The [second combined M5 run](https://github.com/mark0-cn/GoldenHoop/actions/runs/46615982028)
hit an expired GitHub release-asset redirect in the retained template
allocation job. Its [failure receipt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-template-allocation-46615982028-expired-asset.json)
matches 667 source fingerprints on `978751a`, confirms that no guest was
started, and records complete fixture cleanup. The pinned asset helper
now requests revalidation and resolves the original public release URL
once more on the exact stale-signature response. It keeps the pinned
digest and size checks. Both focused downloader regressions passed, and
an actual fetch of the pinned Firecracker archive matched its digest.
Targeted template allocation runs before the next combined gate.

The [focused CSI recheck](https://github.com/mark0-cn/GoldenHoop/actions/runs/46613141131)
passed on `eaee5db`. The [verified receipt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-gvisor-volumes-46613141131.json)
matched all 619 source fingerprints. With a real gVisor worker, upstream
CSI driver and PostgreSQL, it kept the original volume across worker loss,
read the original bytes through a read-only mount, rejected guest and API
writes, and withheld deletion while the original holder was present.
It then confirmed removal of the original claim, backing and owned
fixtures. The real PostgreSQL store regression passed, as did the SQLite
volume admission regression and ordinary CI. The first combined run had
no other failed prerequisite. The same-revision M5 stage remains required
before merge.

The [focused gVisor volume run](https://github.com/mark0-cn/GoldenHoop/actions/runs/46609047324)
verified driver registration and reached the public case. The stored
[failure receipt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-gvisor-volumes-46609047324-failed.json)
matches all 619 source fingerprints at `1b84304` and confirms fixture
cleanup. PostgreSQL reproduced the first mounted sandbox's SQL error:
the attachment conflict query expected five parameters and supplied
four. That query now binds the target once and checks both the original
backing and the target mount name. The dedicated volume job will repeat
the actual PVC lifecycle on the fix before the combined stage is rerun.

The [first combined M5 run](https://github.com/mark0-cn/GoldenHoop/actions/runs/46605279950)
reached CSI driver startup, but the kubelet briefly reported a null
`CSINode.spec.drivers` list. The fixture raised before its receipt could
be written, so that run does not establish CSI volume acceptance.
The fixture now keeps waiting for the exact driver and original node ID
and saves a report on unexpected setup errors. A change to the CSI
fixture triggers its focused job; rerun the combined gate only after its
remaining failures are understood.

The same run's
[gVisor lifecycle report](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-gvisor-lifecycle-46605279950.json)
passed on `7e5254d`, including PostgreSQL worker takeover, event
resumption and exact workload collection through the public batch and
warm-pool APIs. Its
[public Kata report](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-kata-public-46605279950.json)
passed on the same revision. The downloaded receipts matched all 619
and 622 source fingerprints respectively. Neither result substitutes
for the separate CSI case or the final same-revision gate.

All four targeted jobs passed on exact source `bd3a8bf`: ordinary CI,
[public Kata](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-kata-public-46600572969.json),
[private Firecracker](../tests/fixtures/milestone-receipts/m5-kubernetes-firecracker-46600573182.json)
and [public Firecracker](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-firecracker-public-46600573336.json).
The public Firecracker report shows that the reopened worker recovered
the original native VM generation and continued the original command
once. It recovered and collected 32 KiB of artifact bytes, confirmed
the guest had no external interface, and verified the original VM,
reservation CRI sandbox and Pod were collected after explicit deletion
and TTL. The owned node, database, object store, network, volumes and
temporary files were removed.

The [M5 acceptance workflow](m5-stage-acceptance.md) adds the same-revision
gVisor and CSI cluster contracts, public Kata, both Firecracker gates
and a report verifier to the retained stage entry. A
[real kind preflight](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-stage-fixtures-preflight.json) verified
the installed gVisor handler, PID limit and an actual loopback Pod. The
API server admitted all seven prepared CSI objects in dry run. Both
fixtures were removed. These checks do not establish public API and
CSI lifecycle acceptance. Stage verifier tests reject
stale source fingerprints, missing artifacts and unconfirmed native
collection. Full M5 acceptance is still required.

The opt-in Kubernetes Firecracker profile is connected to the public
worker. Start records a stable reservation, a live check uses the
original scheduler placement and native boot, and delete releases the
original held Pod only after native collection. A persisted fence also
prevents late first creation after cancellation. Startup performs a
real guest and collection probe before reporting availability.

Linux control all-targets checking with the Kubernetes feature passed.
The [independent PostgreSQL test](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-firecracker-public-fence-postgres.json)
serialized cancellation against a first prepare, verified the durable
fence and recovered expired probe work within the original scope. The
[two-node RBAC test](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-firecracker-public-rbac-kind.json)
confirmed the reader cannot write Pods, the writer cannot read Nodes,
and unrelated namespaces and nodes are denied. Both disposable fixtures
were collected. The public KVM workflow now checks HTTP command and file
execution, worker session loss, original VM continuity, S3 retention,
guest networking and explicit/TTL collection. It has yet to pass.

The [private Firecracker hardware gate](https://github.com/mark0-cn/GoldenHoop/actions/runs/46597135198)
passed on exact source `7854a60`. The
[verified receipt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-firecracker-46597135198.json)
confirms the original Pod after a lost create reply, one real guest
execution after reconnect, refusal of the wrong node and TLS identities,
and native cleanup before Pod release. It also confirms expiry, original
process and directory collection, and disposal of the owned cluster,
database, network, volumes and temporary fixtures. Public KVM and
combined M5 acceptance remain open.

The Firecracker controller now writes the stable submission, image,
resources and absolute deadline before granting the Kubernetes create.
A replacement controller can observe the held Pod by deterministic name
and record its original UID. It cannot obtain a second grant or bind a
different UID. A cancellation before the grant withdraws the request;
after a grant, a late original Pod is released without binding if stop
won the database lock. The same transaction requests native collection
if binding won first. An uncertain create with an unobserved Pod remains
pending.

The [real PostgreSQL test](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-firecracker-create-postgres.json)
used independent connection pools. It granted exactly one submit,
rejected a different Pod UID and scope, and moved an original boot into
collection when binding won the race with cancellation. A late bind and
another grant both failed. The owned database and test containers and
their temporary credential directory were collected.

The [real kind and PostgreSQL test](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-firecracker-create-kind.json)
sent the original Kubernetes POST without recording its reply. A new
database connection recovered the same Pod UID and could not obtain
another create grant. It also collected a held Pod that arrived after
cancellation and verified the native boot row never existed. The owned
nodes, volumes, backends and temporary access files were absent afterward.

The [authenticated node run](https://github.com/mark0-cn/GoldenHoop/actions/runs/46593651795)
refused an unregistered controller and a mismatched node certificate,
then started a real VM over the registered route. It failed on a native
manager exchange deadline during a guest operation.
The [exact report](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-firecracker-46593651795-failed.json)
confirms the node cluster and PostgreSQL were removed, but did not
establish complete native cleanup. The next run uses the optimized builds
already used by the local Firecracker acceptance and logs the precise
guest operation and elapsed time. If the manager stop reply is missing,
the fixture verifies each original process epoch, jail and cgroup after
the signal fallback before removing its files.

The Firecracker worker has a private mutual TLS route. The controller
reads the exact node from the journal and verifies its TLS name and leaf
certificate. The node verifies the controller pin and exact placement.
The Kubernetes reservation holds its finalizer until the native
collection receipt is durable. Release uses the original UID and a
fresh resource version, preserves unrelated finalizers and never writes
to a replacement.
The [two-node scheduling fixture](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-firecracker-placement-hold-kind.json)
verified the original Pod stayed in Kubernetes after a delete request
until its finalizer was released. It refused a same-name replacement and
confirmed cleanup of its owned cluster, node volumes and kubeconfig.
Linux all-targets checking passed with both the node and Kubernetes runtime
features, and the Windows Kubernetes package passed strict lint.

The [first actual node VM run](https://github.com/mark0-cn/GoldenHoop/actions/runs/46588608280)
booted a real guest and recovered the original native process and
running execution, then timed out waiting for the command to complete.
The [source-verified failed report](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-firecracker-46588608280-failed.json)
confirms the owned test installation was cleaned. The next gate reads
the release file back from the guest, records terminal or last command
state and events, and exercises the TLS route and original Pod release.
Hardware acceptance and the public Firecracker profile remain open.

The private Firecracker node worker now reads a durable original
placement from PostgreSQL. It matches the namespace, Pod and Node
identities and the local boot ID, confirms KVM and pins the original
manager configuration and state directory before native dispatch. The
fixed-image boot uses the Kubernetes submission UUID as its native
identity. After worker reconnect, an exact lookup can recover the same
running VM, including an original start whose reply did not reach the
journal. Stop requires either verified collection of the original
native journal or a durable fence against a late, unstarted create.

Linux all-targets checking with the Firecracker node and Kubernetes
runtime features passed. The dedicated hardware test uses kind, real
PostgreSQL and KVM to check original command continuation, wrong-node and
replacement-Pod refusal, the late-create fence and original resource
collection. Its evidence, the authenticated public path and combined
M5 acceptance remain open.

The [first node-worker job](https://github.com/mark0-cn/GoldenHoop/actions/runs/46587585084)
stopped at strict lint before running a guest. The journal's idempotent
state transitions now use empty arms. No hardware conclusion follows
from the failed job.

Firecracker has a private Kubernetes placement reader. An inert Pod holds
the host CPU and memory charge; required affinity restricts scheduling to
registered nodes in the administrator's pool. The receipt pins the
original namespace, Pod, Node and observed boot IDs. In a real two-node
[kind run](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-firecracker-placement-kind.json), the
scheduler left the reservation unbound while the registered node was
cordoned even though the other available node shared its pool label. It
placed the reservation after uncordon. The reader refused a different
Node UID, a same-name replacement Pod, and an altered Pod resource budget.
Both owned nodes and their volumes and kubeconfig were removed. The
placement reader does not yet dispatch or collect Firecracker VMs.

The [public Kata hardware gate](https://github.com/mark0-cn/GoldenHoop/actions/runs/46579946163)
passed on exact source `951b0e0`. At 35 seconds after requesting deletion,
the original Pod was already absent from the API, but one original CRI
sandbox remained and the journal was still collecting. The fixture waited
for original Pod, allocation, CRI sandbox, QEMU epoch and runtime directory
absence and the acknowledged native receipt. Explicit deletion and TTL
collection both passed. The [source-verified report](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-kata-public-46579946163.json)
records takeover of the original VM without command replay, API restart
replay, 32 KiB of retained and collected artifact bytes, no SQLite state,
and successful disposal of the owned backends, node, network and volumes.
This accepts the tested public Kata configuration. Kubernetes Firecracker
VM operation and the combined M5 acceptance remain open.

The public Kubernetes worker accepts an explicit Kata isolation profile.
It uses the same journal and scopes discovery, probes and expiry to the
configured isolation. The original submission, Pod, workload container
and VM binding must agree before an agent call. Availability requires
both a response from the original supervised guest and confirmed
collection of the probe. A collection transaction refuses to close a
generation owned by a different isolation.

The Linux worker build and 11 Kubernetes unit tests passed. The real
PostgreSQL fixture verified that a cross-runtime collection rolls back
and leaves the original prepared Kata row untouched. The separate
public Kata hardware gate exercises ordinary HTTP creation, execution,
files, retained artifacts, worker session loss, replay and original VM
collection. The native-only gate does not depend on those fixture services.

On `6f7d36d`, [general CI](https://github.com/mark0-cn/GoldenHoop/actions/runs/46577209132)
and the [native Kata gate](https://github.com/mark0-cn/GoldenHoop/actions/runs/46577209429)
passed. The focused public gVisor run also passed against real Kubernetes,
runsc, PostgreSQL and RustFS. The
[first public Kata run](https://github.com/mark0-cn/GoldenHoop/actions/runs/46577209398)
passed takeover of the original VM and API restart replay, then timed out
while waiting for explicit deletion. Its
[failed run record](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-kata-public-46577209398-failed.json)
confirms the owned test cluster was removed. The next run samples the
allocation, node and journal while waiting within the native collection
budget. Explicit and TTL collection both require the journal's native
receipt to be acknowledged and the original objects and VM to be absent.


The [native Kata route run](https://github.com/mark0-cn/GoldenHoop/actions/runs/46571519204)
passed for the exact `0459491` runtime. Its
[hardware report](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-kata-agent-route-46571519204.json)
records a 128 KiB binary round trip, the original command's exit status
and completion event, UID/GID 1000 and the 96-task guest limit. It refused
a held init, a different Pod UID, an unregistered controller certificate,
the gVisor selector and an unsupported method. The original native
objects and owned fixtures were collected.

The control journal now prepares managed Kata requests from an
administrator-pinned supervised scope. It retains the control receipt hold
and never uses a gVisor intent to resolve a Kata generation. Two actual
PostgreSQL pools returned the same intent; after withdrawal and reconnect,
neither a fresh dispatch nor a change of runtime was permitted.
The [Kubernetes admission run](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-kata-control-admission-kind.json)
accepted the pinned Kata request through the scoped writer, refused a
changed RuntimeClass UID, image or task limit, and refused release of the
receipt before collection. The same policy still admitted gVisor. These
checks do not publish the Kata profile; a separate hardware run exercises
the control receipt and the public Gateway still needs integration.

The private Kubernetes node route accepts an explicit Kata agent request
for a released supervised allocation. The client pins the original node
certificate; the node re-reads the Pod, allocation and runtime class and
checks the original QEMU, shim and container before opening the one-use
CRI stream and again before consuming it. Only ordinary command, event
and file operations can use this route. A missing reply remains
unconfirmed and the route never tries a different runtime.

Linux all-targets checking and the 11 non-fixture Kubernetes tests passed.
The Kata hardware fixture now checks a routed binary file round trip,
a completed guest command, the held init, a different Pod UID, an
unregistered caller certificate, and refusal of the gVisor route. This
change does not publish a Kata profile; the native route and public gateway
have separate acceptance checks.


The [public gVisor PostgreSQL contract](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-postgres-control-kind.json)
passed on Kubernetes v1.36.4 in kind with real runsc and RustFS. The API,
worker and Kubernetes reservation journal shared one PostgreSQL database.
After terminating the exact worker's database session during a command,
the successor recovered the original Pod and allocation UIDs. The
command had one result, its original output and resumable events. A
retained artifact kept its original bytes after source deletion and was
then explicitly collected from RustFS. Requested deletion and absolute
expiry removed the original Pods and allocation objects. The local runc
PostgreSQL contract also passed with the shared fixture helpers.

The runner installs the journal schema in a disposable PostgreSQL
database before starting the API. It transfers secret files as bytes and
checks that the Linux binaries copied into kind match their inputs. The
owned Pods, allocations, database and artifact containers, node volumes,
cluster network and task images were verified absent. Public Kata,
Kubernetes placement of node VMs and the full M5 acceptance are still open.

The API and worker can now share PostgreSQL metadata. Build
`goldenhoopd` with `postgres-metadata` and select the same database in
both processes using `--postgres-url-file`. Worker startup requires an
explicit S3 artifact backend. SQLite remains the default, and the local
Firecracker image coordinator still uses SQLite.

Only one worker can acquire the installation's PostgreSQL session lock.
Worker writes check the lock through the original session inside their
transaction. The worker cannot reconnect after losing that session and
exits so a new process can recover durable intent and observe the runtime.
This requires a direct or session-pinned database connection. Runtime
effects already submitted need reconciliation by the next owner.

The [process contract](../tests/postgres_metadata_contract.py) passed
against PostgreSQL 17, RustFS, and a Docker runc development sandbox. It
refused a second worker and local artifact storage. Terminating the exact
worker database session stopped the old process. The next worker recovered
the original container, and the restarted API replayed the same sandbox
and operation IDs. It returned the original artifact bytes after source
sandbox deletion, then removed the S3 object and all owned fixture
resources. No local SQLite state appeared. The shared store contract also
refused an old worker write after a replacement acquired the lock.
Conflicting database options and malformed URL files failed without creating
SQLite state. The 224 targeted control and store tests, five explicit
PostgreSQL fixture tests, and strict Clippy for both packages passed.

These results cover the control metadata path. Combined Kubernetes
acceptance, including public Kata and Kubernetes placement of node VMs,
still requires a real cluster run.

The first PostgreSQL control storage increment records one installation
identity and ordinary root sandbox creation in a dedicated schema. The
idempotency key, quota charge, pending sandbox and operation, root scope
and append-only audit rows commit together. It shares allocation validation
and installation quota checks with SQLite. Remote database connections
require certificate and hostname verification. The API and worker still
use SQLite for public control state.

Two independent pools connected to PostgreSQL 17.12 as the database owner
without superuser privileges. Concurrent bootstrap kept one installation
identity; a duplicate request returned the original IDs, a changed request
conflicted, invalid input left its key reusable, and only one request fit
the last CPU quota. Database access was refused when the schema was
granted to another principal. A direct audit truncate was refused. The
committed records matched before and after a database process kill and
restart, and the owned test container and volume were verified absent.
The store's 139 existing tests and targeted Clippy checks passed.

The PostgreSQL v2 migration preserves installations and existing create
records. It records a single startup dispatch before any runtime call
and commits the matching readiness observation and create operation
together. Stop intent is durable and keeps the quota reserved. A
dispatched root can release that quota only when the trusted runtime
worker reports collection and permanent closure of the original
dispatch. The store refuses the wrong dispatch or known runtime handle
and retains the matched handle for reconciliation. These are private
storage operations; they do not yet select PostgreSQL in the running API
or worker.

PostgreSQL 17 tests covered concurrent v1 upgrade, exactly one startup
claim, a ready observation, coalesced stop intents, refusal of missing
and crossed collection receipts, and releasing quota only after the
matching receipt committed. After SIGKILL and restart of the database,
a new client process rediscovered the outstanding dispatch and refused
both a repeat launch and collection without evidence. All committed
records matched before and after the restart. The disposable database
container and its volume were removed.

To repeat these database tests, point
`GOLDENHOOP_TEST_CONTROL_POSTGRES_URL` at a fresh database owned by a
non-superuser. Run `cargo test -p goldenhoop-store --features postgres
--test postgres_control postgres_control_authority -- --ignored --exact`.
Then stop and restart that database without deleting its data, refresh
the connection URL if the fixture's port changes, and use the same
command with `postgres_control_recovery` instead.

PostgreSQL schema v3 installs the 50 business tables used by the public
store alongside the native installation record. It ports the SQLite
state and audit guards to PostgreSQL and preserves the existing root
dispatch, operation and collection identities during upgrade. Nested
JSON used in exact template comparisons retains its serialized form.
The schema preserves FIFO with an explicit sequence on code runs and
locks the original volume backing before admitting its attachments.

PostgreSQL 17.12 prepared all 436 shared store statements against this
schema. The remaining query is the local image dispatcher's SQLite
path lookup. The PostgreSQL tests used separate disposable databases
to verify fresh creation, concurrent v2 upgrade with original startup
ticket, idempotency and audit history, and recovery after SIGKILL. They
also verified the volume writer, original pool claim, append-only audit
and credential collection guards. Use
`GOLDENHOOP_TEST_CONTROL_POSTGRES_LEGACY_URL` for the dedicated v2 fixture
and run `schema::postgres_control_upgrade_from_v2` with `--ignored --exact`.
These SQL prepares verify statement compatibility independently of
connection selection and row decoding.

The shared `Store` now opens either engine. SQLite keeps its existing
private file, WAL, foreign keys and immediate write transaction. The
PostgreSQL connection uses the same advisory write lock as the migration
and native control adapter. PostgreSQL reads inside a transaction keep
one snapshot. A database cannot switch protocols while it has an
uncollected native startup ticket, and a native adapter already open at
cutover cannot write after the new protocol owns the database.

The same store contract exercised worker registration, concurrent
idempotent creation, quota rollback, state observations, batch creation,
termination and audit on SQLite and PostgreSQL. The SQLite case also
reopened a path with spaces, percent signs, a hash and Unicode. After a
PostgreSQL process kill, a new connection read the original completed
operation by its idempotency key and the former writer was still refused.
The 140 storage regression tests, all five explicit PostgreSQL fixture
tests, strict store lint and the default control build passed. Test-owned
database containers and volumes were removed.
The PostgreSQL contract and recovery cases use a third disposable
database via `GOLDENHOOP_TEST_CONTROL_POSTGRES_SHARED_URL`, with tests
`shared::postgres_shared_contract` and `shared::postgres_shared_recovery`
run separately around the database restart using `--ignored --exact`.

The public store now uses numbered bind parameters in its 405
parameterized queries and one entry point for its 136 write transactions.
Row and transaction types sit behind the shared store boundary. The
queries use explicit conflict keys, return the inserted audit sequence
directly, and declare the expected width of resource totals. The SQLite
transaction still acquires its write lock before reading state.
SQLite prepared all 437 store queries against schema v31. The 139
storage tests and targeted Clippy checks passed. The API and worker have
not switched databases: the shared PostgreSQL schema, remaining
dialect-specific operations and end-to-end acceptance are still required.

The Kubernetes node reader has a private Kata runtime-rs QEMU observer.
It checks the original Pod, pinned RuntimeClass, containerd sandbox, Kata
state and QEMU's original shim. A live VM must hold a KVM VM descriptor;
opening the KVM device alone is insufficient. The [native Kubernetes run](https://github.com/mark0-cn/GoldenHoop/actions/runs/46522254300)
at `9057a50` confirmed a real Kata Pod, refused runc registered behind the
same handler and a request for the wrong Pod UID, and verified that the
original QEMU and shim processes, CRI objects and state directories were
gone after deletion. Its [receipt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-kata-native-46522254300.json)
also records the original 64 MiB shared memory mount, the VM's use of the
fixture's 3 GiB mount and restoration and collection of the fixture.

The reservation controller accepts the same exact Kata handler.
Administrators can select a disconnected Kata reservation profile by
pinning its RuntimeClass and startup guard digest. The controller records
the original Pod with its guard and leaves passive reservations unscheduled.
Admission rejects changes to the approved guard and early scheduling of
passive reservations, including requests from the Operator. A guarded
reservation can still expire and be collected.
The focused local Kubernetes v1.36.4 kind fixture recorded its original
Pod, denied a scheduling gate removal dry run from the Operator account
and collected the original unbound Pod at expiry. The Linux Kubernetes
crate suite passed 10 tests; three separate backend tests were skipped.

The [native Kata network run](https://github.com/mark0-cn/GoldenHoop/actions/runs/46525263017)
at `19ef3f2` verified a separate CNI dummy link for containerd's required
Pod address. Kata runtime-rs used the `none` model: the original QEMU had
no network backend and its guest had only loopback. Two routed control Pods
connected normally, the guest reached its local listener, and connections
between the guest and its routed peer failed in both directions. The
[receipt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-kata-network-46525263017.json) records
collection of the original VM, network namespace and IPAM allocation.
The operator generates this chain from a canonical, node-local IPv4
subnet. The [generated-config run](https://github.com/mark0-cn/GoldenHoop/actions/runs/46526738897)
at `c59c33f` installed its exact output and passed the hardware checks
again; see its [receipt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-kata-generated-cni-46526738897.json).

Kata's local startup path now waits in a trusted init container. The
node checks the pinned init image and the original pending Pod, CRI
container and VM twice, including the disconnected QEMU and the dummy
CNI link. It sends only the fixed authorization command to that init.
The guard checks for guest loopback before waiting and before it exits.
Authorization does not report that the workload has started; that
requires a separate observation of the original Pod. The [hardware run](https://github.com/mark0-cn/GoldenHoop/actions/runs/46534159590)
at `dacffd8` refused ordinary CNI and a different guard digest. It observed
the same QEMU and shim processes before authorization and after the
workload became ready. Its [receipt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-kata-startup-46534159590.json)
also records cleanup of the original VM, CRI objects, CNI resources and
the test cluster. The public Gateway does not advertise Kata.
The [first startup run](https://github.com/mark0-cn/GoldenHoop/actions/runs/46529192282)
stopped while copying the OCI archive into kind's /run tmpfs. Copying
through the disposable node's ordinary root filesystem was verified on
local kind, including digest import and init refusal with an attached NIC.
The [next native run](https://github.com/mark0-cn/GoldenHoop/actions/runs/46529897199)
kept the correct init held because its QEMU options included Kata's
inherited root disk descriptor. The [failed receipt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-kata-startup-storage-46529897199.json)
is retained. The [follow-up run](https://github.com/mark0-cn/GoldenHoop/actions/runs/46531435076)
showed that checking the launch descriptor number was still wrong:
[QEMU duplicates that descriptor and then closes the original number](https://github.com/qemu/qemu/blob/66964fa3f38311d8deb700c8ef5fc52578573c6b/system/vl.c#L587-L615).
Startup verification now checks the matching read-only block node and
uses the trusted guest image inode to find a live read-only descriptor.
The CNI topology and VM options must both pass before authorization.

The private node tool can now record the paused VM before it authorizes
the init. Authorization rechecks that witness, including the original
CRI endpoint, VM process epochs, network namespace, and owned IPv4 lease.
After deletion, the node issues a collection receipt only when the
original Pod, VM and shim epochs, CRI records, state paths, network
namespace, and original IPAM lease are all gone on the same runtime.
The hardware fixture compares this receipt against independent inventory
and checks that a live VM or a different Pod cannot be recorded as collected.
The [native collection run](https://github.com/mark0-cn/GoldenHoop/actions/runs/46536122609)
at `3bdf4df` passed those checks and rejected a changed startup witness.
The [raw report](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-kata-collection-46536122609.json)
ties the verified collection to the same original Pod, VM, and runtime.

The Operator now has an internal Kata lifecycle for allocations that
explicitly require native collection. The node worker uses the existing
certificate pins and only accepts fixed Kata operations. It independently
reads the original allocation and rejects changes to its generation, UID,
or resource version, and refuses authorization near expiry. The Operator
records the node certificate and VM witness before the single authorization
attempt. After interruption it observes the same guard exit, running
workload, and VM epoch before recording release. It retains the allocation
until it receives collection evidence from the original worker. A bound Pod
without a recoverable VM witness remains pending and cannot free capacity.
The updated Linux Operator, node worker, and guard built and 11 Kubernetes
crate tests passed. Local kind accepted the new CRD and admission objects,
refused early scheduling for a passive reservation, and collected the
original unbound Pod at expiry. The [routed hardware run](https://github.com/mark0-cn/GoldenHoop/actions/runs/46538769310)
at `7b4e637` confirmed that an unregistered certificate left the guard held,
the approved Operator started the same Pod, and a replacement Operator
collected the original VM. The [raw report](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-kata-operator-46538769310.json)
also records collection of the test cluster.

The internal Kata profile now accepts an administrator-pinned supervisor
image and a fixed guest task limit. The non-root init stays held until the
node authorizes the original VM. The supervisor checks the hard and soft
guest limits before binding its private socket, uses one workload UID,
and rejects requests that would create separately attributed contexts.
Kubelet checks the supervisor's local socket with a fixed readiness
probe before the Operator can confirm the workload. No guest network
endpoint or daemon socket is exposed. Local Linux verified the requested
96-thread limit in the spawned work, UID 1000, no new privileges, an
agent-written file read by the workload, and refusal of an unsupported
context request. The fixed probe passed only after the local supervisor
started. A real Kubernetes API admitted the pinned probe and rejected
a changed command. The agent and Kubernetes suites passed 19 tests.
Kata command and file dispatch is not registered publicly.

The [first supervised hardware run](https://github.com/mark0-cn/GoldenHoop/actions/runs/46541684844)
stopped before supervisor startup: the Operator could not yet prove the
reservation admission policy, and the 14-second fixture deadline did
not reach its 30-second retry. Its [report](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-kata-supervisor-46541684844-failed.json)
confirms collection of the test cluster. Following [Kubernetes' policy integration tests](https://github.com/kubernetes/kubernetes/blob/v1.36.4/test/integration/apiserver/cel/validatingadmissionpolicy_test.go),
the fixture now waits for the exact policy and binding rejection through
a server dry-run, and then confirms that the gated dry-run passes.
The raw and supervised Kata scopes passed these checks on Kubernetes
v1.36.4 without creating a Pod. The local node, network, volume and
temporary access files were verified absent after the fixture.

The [next hardware run](https://github.com/mark0-cn/GoldenHoop/actions/runs/46544777010)
passed the admission preflight and collected the original standalone VM,
CRI objects, network namespace and IPAM allocation. Its [failed report](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-kata-supervisor-46544777010-failed.json)
confirms the cluster was collected. The routed Pod's QEMU did not reach
the Kata guest agent over vsock; the GoldenHoop supervisor had not
started. The failing job recorded a routed QEMU boot with 160 MiB.
Following [Kata 4.4's runtime sizing guidance](https://github.com/kata-containers/kata-containers/blob/4.4.0/docs/how-to/how-to-size-sandbox-overhead-runtime-rs.md),
the fixture now budgets 256 MiB for the guest separately from the
unchanged 128 MiB workload limit and accounts for 320 MiB of total Pod
overhead. Local validation confirmed the TOML override and fixture syntax.
The hardware assertion reads the original QEMU memory argument and Pod
limit; the previous failure does not establish that memory caused the
vsock error.

The [sized Kata hardware run](https://github.com/mark0-cn/GoldenHoop/actions/runs/46547800178)
passed at `f785c4b`. The [raw report](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-kata-supervisor-46547800178.json)
confirms the 128 MiB container limit and 384 MiB QEMU guest, the fixed
kubelet readiness probe, the guest hard and soft task limits of 96,
and no new privileges. An unregistered controller could not authorize
startup; the registered controller released the original Pod and its
replacement confirmed collection of the same VM. The report also
confirms the fixture node, network and volume were removed.

The [first hardware run](https://github.com/mark0-cn/GoldenHoop/actions/runs/46517102624)
passed the same-handler runc refusal and collected its disposable cluster,
as recorded in the [failed native report](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-kata-native-first-46517102624.json).
The real Kata Pod could not start: the kind node lacked a system D-Bus
for Kata's systemd cgroup manager. The fixture now starts and verifies an
independent system bus inside the disposable node before scheduling Kata.

The [system-bus retest](https://github.com/mark0-cn/GoldenHoop/actions/runs/46518491452)
verified the node's systemd D-Bus and the same-handler runc refusal.
The [report](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-kata-native-vsock-46518491452.json)
records successful fixture collection. The Kata agent connection timed
out over vsock, so the original live VM and its collection remain
unverified. The targeted gate now captures QEMU guest boot messages and
allows a bounded 30-second agent startup window.

The [boot-log run](https://github.com/mark0-cn/GoldenHoop/actions/runs/46519942810)
showed QEMU failing during kernel startup with `kvm run failed Bad address`
before the vsock timeout. QEMU was backing 2 GiB of guest RAM with
`/dev/shm`. Independently checking the same kind node image showed its
private Docker shared memory was 64 MiB. The fixture now measures that
mount, adds a separate tmpfs in the disposable node, verifies the original
QEMU used it, and restores the original mount after confirmed collection.
The [failed boot report](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-kata-native-boot-46519942810.json)
is retained. The [first mount retest](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-kata-native-mount-46521257746.json)
stopped before Kata because the kind entrypoint marks its mounts shared.
The fixture now requires a node-owned IPC namespace and makes just that
node's /dev/shm private before adding the test mount.

The public Kubernetes gVisor profile now admits managed CSI volumes
after a writable and read-only startup probe and collection of its
original backing. The [real public contract](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-public-csi-kind.json)
used the HTTP API to create a volume, write a file in one Pod, force a
Worker restart, and attach the same claim to a different read-only Pod.
The replacement Worker recovered the original live Pod and PVC. The
read-only sandbox kept the original bytes and refused writes both in
the file API and at the kernel boundary.

The fixture also verified idempotent creation, quota while a volume is
reserved, refusal and cleanup of a competing reader, and collection
after the last holder closes. The original PVC, PV and host CSI directory
were gone before capacity was reused. Kata, Kubernetes node VMs, the
shared cluster control store and full M5 acceptance remain open.

The private guarded gVisor reservation path mounts a managed CSI volume
under `/workspace/volumes`. In the
[kind attachment fixture](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-csi-attachment-kind.json),
one Pod wrote bytes to the original claim and a different Pod read them
back with read-only access. Opening the file for writing returned
`EROFS` inside the latter sandbox.

The same test refused direct submissions without a journal, a second
holder while the original was running or collecting, and reuse after
unmount while the collection record still awaited acknowledgment. The
original node's CSI teardown and PostgreSQL receipts freed each lease.
Explicit deletion reclaimed the PVC, PV and CSI backing directory.
This test covers the private reservation path under the public integration.

The [Kubernetes managed volume provider](kubernetes-managed-volumes.md)
commits one CSI claim creation decision to PostgreSQL and binds the
original PVC and PV UIDs. In the
[real kind fixture](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-csi-volume-kind.json), two
database connections raced for one dispatch. A new connection recovered
the original binding after the create reply was discarded. A stop before
dispatch stayed withdrawn, while absence after a committed but uncertain
dispatch stayed unresolved.

The scoped writer could not remove an unrelated claim or access workload
Pods or Secrets. Admission refused a replacement claim and a Pod that
attempted an unauthorized mount. During collection the record stayed
pending after the PVC was gone and the original PV was still held. The
test confirmed removal of the original CSI backend directory and recovered
the durable collection receipt from a fresh connection. The fixture was
removed. This provider test exercises provisioning and reclamation on
their own, without a workload.

The public warm pool keeps ready Kubernetes gVisor sandboxes private
until assignment. Competing claims for one slot produced one assignment.
Its key returned the same sandbox and create operation after the pool
replenished and after retirement.

The [real kind evidence](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-public-warm-pool-kind.json)
records a refused claim after the Worker's readiness observation expired.
A replacement Worker observed the original allocation and Pod, and the
claim preserved their absolute expiry. The next claim used a new Pod with
an independent workspace. Retirement collected the unused standby while
the two assigned Pods remained available for ordinary sandbox cleanup.
PostgreSQL confirmed all twelve original exits in the combined pool,
batch, and Gateway fixture. Temporary fixture resources are gone.
Kata, node VMs, volumes, the cluster control store, and full M5 acceptance
are still open.

The public sandbox batch API admits up to 16 independent members in one
control transaction. It reserves aggregate quota and keeps the same member
and operation IDs on retries. Users can stop the whole batch or any member
through HTTP, the Rust CLI and SDK, or the Python SDK.

The [kind and PostgreSQL batch evidence](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-public-batch-kind.json)
records a Worker outage after three allocation objects were confirmed and
before any Pod started. All three original allocations were used after
restart. A quota rejection added no reservations, each workspace stayed
independent, and stopping one sandbox preserved its siblings. Whole-batch
stop collected the original Pods and allocation objects, and PostgreSQL
recorded the original native exit receipts. The fixture and its access
files were removed.

The public Gateway now registers the opt-in `kubernetes-gvisor` worker only
after observing a real Agent and collecting the original startup probe.
The [actual public contract](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-public-gateway-kind.json)
verified authentication, rejected an unsupported task limit before native
creation, and wrote, read and removed a 192 KiB file through HTTP. The
worker was killed during a command. After restart the same Pod and
allocation UIDs returned exit code 7 and distinct output streams. A
file written by the command showed one invocation, and resuming the
HTTP event stream reproduced the remaining persisted events.

Explicit deletion and a separate TTL expiration both collected their
original Pods and allocation objects. PostgreSQL retained native exit
receipts for both public workloads and both readiness probes. This
verifies the first public gVisor Pod profile. Temporary fixture services and
access data are gone.

The supervised Kubernetes node route can enforce the immutable host budget
before an Agent request. It locates the original gVisor Sentry's Pod cgroup
through CRI and checks the kernel's PID, CPU and memory limits. In the
[kind and PostgreSQL fixture](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-host-budget-fence.json),
the original Pod had 256 host tasks, 250 millicores and 384 MiB. Widening
its PID limit to 257 refused an Agent call; restoring it restored access.
The same Pod passed file and command checks and was collected with its
original native exit receipt after a worker outage and operator restart.

The PostgreSQL journal can close a generation before its first preparation.
Separate connections raced prepare against closure and could not authorize
a create after closure; a new pool also refused late preparation. The
fixture cluster, database, image tags, volume and access files are absent.
This establishes the host budget and durable stop boundary for a future
public runtime driver. The Gateway and the full M5 acceptance are open.

An approved Kubernetes gVisor image now runs the existing Rust agent behind
the private node route. The worker sends one request on CRI v4 stdin for the
original Pod and accepts the reply only with an explicit successful native
stream result. The [actual kind test](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-agent-cri-kind.json)
round-tripped a 192 KiB binary file across multiple frames and recovered a
command's distinct stdout, stderr and exit code 7 across separate connections.
It also rejected an unregistered caller, a foreign Pod UID, and raw
supervisor exec. The command ran as UID 1000, could not connect to the
agent socket, and saw loopback only and no Kubernetes credentials.

The same fixture confirmed original Pod exit after the worker outage,
operator restart and CRI record collection. Its node, volume, images,
listeners, credentials and temporary access files were removed. Linux
transport tests additionally rejected a complete agent frame without a
native success status. The transport is ready for worker integration;
the public Gateway and complete M5 acceptance are still open.

The M5 branch now includes the accepted M4 commit. A guarded gVisor
reservation can opt into native exit confirmation. In the
[actual kind test](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-native-exit-kind.json), the
operator first recorded the running container through its pinned worker.
The worker then went offline, the original Pod reached a terminal phase,
and kubelet reclaimed the original CRI record. The Pod and its allocation
remained pending across an operator restart and refused an early control
acknowledgement. After the original worker returned, it confirmed the
stored runtime identity and that no original CRI entries were active.
The operator saved the matching exit receipt before releasing the Pod;
the control writer then acknowledged the original API collection.
Both runs' nodes, volumes, images and access files were collected.

This verifies the tested same-runtime restart path. The receipt does not
authorize reusing the allocation name. The public Gateway and the full
M5 and M6 acceptance gates remain open.

The Kubernetes operator now retains the original released Pod's node in its
allocation receipt. The [two-node gVisor test](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-node-inventory-kind.json)
queried the trusted node over mTLS and observed one ready sandbox and one
running container. After TTL and API object deletion, the same Pod UID still
resolved to that node: CRI reported a retained sandbox record, zero ready
sandboxes and zero running containers. The replacement UID, wrong worker,
unregistered caller and unreachable worker all returned errors. The fixture
listeners, credentials, nodes, volumes and images were removed.

This is a point-in-time native inventory. A node teardown barrier, public
Gateway integration and the rest of M5 still require verification.

The Kubernetes control path now commits allocation decisions and collection
receipts to PostgreSQL. The [real PostgreSQL and kind test](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-postgres-reservation-kind.json)
granted one create across two pools, discarded the Kubernetes write response,
and recovered the original UID from its persisted intent. It retained an
unresolved decision without replay, handled a stale Kubernetes version,
and committed the collection receipt before acknowledging it. All four
fixture rows remained unchanged after a PostgreSQL process kill and restart.
The temporary containers, volumes, images and access files were removed.
The public Gateway and full cluster deployment remain open.

The control plane can prepare, submit and recover an immutable Kubernetes
allocation and request collection of its original UID. The
[real kind test](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-control-reservation-kind.json)
discarded the submission response, recovered the original intent, then
requested deletion while the operator was stopped. The restarted operator
collected the original Pod and the reachable node showed its native
container stopped. Admission retained the collection receipt until
acknowledgement and refused early removal. The old UID could not modify
an exact spec copy under the same name. Scoped permissions and fixture
cleanup passed. The public Gateway and control-store integration remain open.

A private Tonic route now uses the Kubernetes placement of the original
released Pod and verifies the worker and controller TLS identities. The
[two-node kind fixture](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-node-route-kind.json)
sent requests from the second node and received an exact exit code and output
from the original workload. A missing mapping, an authenticated worker with
the wrong node identity and unregistered certificates were refused. After
the timeout reported an unconfirmed result, the workload showed just one
dispatch. The original allocation was collected at TTL; both listeners,
credentials, fixture nodes, their volumes and images were removed. The
public Gateway, streaming and durable execution recovery remain unverified.

Trusted Linux nodes can now execute a bounded command in the original released
Kubernetes workload. The node checks the Pod UID, guarded state and native
gVisor container before calling CRI. The [real kind fixture](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-node-exec-kind.json)
proved exit codes 0 and 7, exact stdout and stderr bytes, refusal of a foreign
UID and oversized output, and an unconfirmed result after timeout. The test
reader could neither use `pods/exec` nor write Pods or read Secrets. The
original Pod completed collection at TTL, and the test node, volume, temporary
images and credentials were removed. Public routing and streaming are still
unverified.

Managed Kubernetes activation now releases the original gVisor loopback Pod
on explicit intent. In the [real kind fixture](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-activation-kind.json),
the operator's service account released the gate and a new controller
observed the same running Pod and container before recording `Released`.
The workload proved loopback socket traffic. Wrong identities, guard edits,
and an inactive admission binding did not release a Pod. A same-name
replacement was left untouched. At TTL the original Pod UID was absent
and the node reported no active container in its CRI sandbox. The public
runtime profile and the other M5 backends are still unaccepted.

The Kubernetes reservation reconciler now pins a trusted init image for a
dedicated gVisor loopback RuntimeClass and refuses dispatch without the
expected guard. A [real cluster startup fixture](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-loopback-kind.json)
ran the exact init container returned by the API. The first workload dial
received `ENETUNREACH`, and loopback remained usable. Under connected gVisor
and ordinary runc, the init process failed and CRI showed no application
container. The managed Pod still retains its scheduling gate.

The Kubernetes controller now checks the dedicated namespace's default-deny
NetworkPolicy before creating a reservation. The API fixture refused dispatch
with a missing, widened, or additional policy. The operator service account
could list policies only in its own namespace and could not write them. A
[separate gVisor probe](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-network-kind.json) ran under
the node's `runsc` handler and observed denial of both TCP directions after
the generated policy took effect, while the two listeners stayed healthy.
This verifies the baseline and the tested packet paths. The reservations
remain gated pending a startup-time enforcement contract.

The Kubernetes operator now requires active admission before dispatching
a Pod reservation. In a [real Kubernetes fixture](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-admission-kind.json),
the API server denied removal of the scheduling gate and a change to the
installation identity, and admitted a valid dry-run preview. The
controller refused to create a Pod when the rule was absent. Both
fixture clusters and their temporary access files were collected.

The Kubernetes reservation reconciler now runs continuously through
`goldenhoop-kube-operator`. It lists owned intent on startup, watches
allocations and owned Pods in one namespace, and schedules TTL collection
even without a watch event. The [real API and RBAC fixture](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-operator-kind.json)
exercised the generated service account's allowed and denied requests
and recovered an original Pod after shutdown and restart. The fixture
cluster and temporary access files were collected. A runnable Kubernetes
profile is still unverified.

M5 has an internal Kubernetes Pod reservation reconciler. It records a
create attempt before sending it, recovers only a Pod matching the original
allocation, and collects by the observed Pod UID. A real Kubernetes v1.36.4
scheduler kept the reservation gated; the test also verified that a same-name
replacement survives collection. Both fixture clusters and temporary files
were removed. See the [reservation contract](kubernetes-reservation.md) and
[fixture evidence](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m5-kubernetes-reservation-kind.json). This step
does not register a runnable Kubernetes profile.

The [second public KVM run](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-volume-snapshot-hardware-receipts.json)
passed the installed probe and independent read-write restore. The original
live writer encountered a busy store lock during a supervisor status read.
The old handler changed the VM phase to Unknown and collected it without
normal shutdown, leaving ext4 unable to boot read-only. The fixture and its
backings were collected; the remaining public restore coverage is unverified.

A busy native metadata read before a lifecycle effect now yields a retryable
response while preserving the original VM. An explicit stop gives its
original mount read one bounded retry interval before requesting guest
quiescence. Changed identity and uncertain post-effect replies keep the
existing fencing behavior. The next [KVM fixture](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-volume-metadata-contention-fixture-preflight.json)
holds the exact owned quota lock and confirms that the same writer survives,
then checks clean stop and both public restore modes. The
[focused Linux evidence](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-volume-metadata-contention-linux.json)
also checks bounded retry and refusal of a changed mount identity.

The [M4 stage acceptance workflow](m4-stage-acceptance.md) now calls the
software, retained backend and required Firecracker contracts from one
commit. Its verifier expects 28 jobs and 91 reports, checks source
fingerprints against Git blobs and requires runtime collection evidence.
The workflow is prepared; a focused public KVM pass is required before the
full stage run can supply acceptance evidence.

The [native bound-restore KVM run](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-volume-snapshot-hardware-receipts.json)
passed 24 groups and completed collection. The first public run reached
the point where its installed probe had imported the snapshot, then could
not start a second VM under the fixture's memory and rootfs budgets. It
collected both original backings, the snapshot, and the fixture.

The installed probe now releases the source VM before starting the restored
VM. It measures the original detached disk before and after the restored
guest writes to its copy. The public fixture budgets two live rootfs
instances because it deliberately tests both workloads running together.
A named-volume boot can require the installed snapshot capability when its
probe has passed.

An unsettled create can now ask the authenticated manager about physical
collection of its original generation. Request, expiry, selected image and
mount identities must agree. An absent lookup or an unclassified error
leaves collection unconfirmed. An observed startup failure retains its
result through cleanup retries until its original VM and leases are closed.

[Focused Linux validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-volume-snapshot-boot-closure-linux.json)
and [public KVM fixture preflight](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-volume-snapshot-boot-closure-fixture-preflight.json)
cover this increment. The new public hardware gate and combined M4 stage
acceptance remain pending.

The Firecracker installation now checks volume snapshot readiness before
advertising it. The probe writes a nonce to an owned guest disk, captures and
restores it, changes the restored copy, and rereads the unchanged source.
It records the original capture, restore, volume and lease identities before
issuing side effects. Restart recovers incomplete probes first. A cached
success must match the current configuration and the original stores, and
the manager must recheck the exact cleanup of both VMs and all three disks.

[Focused Linux validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-installed-volume-snapshot-probe-linux.json)
passed 57 test executions on 512 exact inputs; workspace Clippy, formatting
and schema export comparison passed. The
[public KVM fixture preflight](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-installed-volume-snapshot-probe-fixture-preflight.json)
checks the fixture and its case plan. The installed probe and authenticated
read-write and read-only restore on hardware are pending this gate.

Volume snapshot restoration now calls the authenticated Firecracker manager.
It verifies the original snapshot publication and destination store, spends
one import permit, and reconciles under the original binding after a lost
reply. Under the destination quota lock, an unused restore is permanently
closed at the same name the producer must claim. Its output IDs remain in
history, so neither a delayed import nor the blank-volume formatter can
adopt them. A missing lookup, replaced store or unowned disk proves nothing.
A failed original import requires freshly observed absence and closed leases
for the complete group before SQL releases resources.

The Worker boots only after recording all original import references and
leases. The successful restoration response returns the newly mounted volume
IDs, names and read-only settings; rootfs and memory responses are unchanged.
Cancellation retains the original import and disposes of any late outputs.

[Focused Linux validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-volume-bound-restore-linux.json) passed
57 test executions, including root-owned file tests
for fail-closed import, refusal replay, orphan preservation and collection.
The Worker restart test uses synthetic native replies. Strict workspace
Clippy, formatting and schema export comparison passed.
The [hardware fixture preflight](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-volume-bound-restore-fixture-preflight.json) covers
the planned inputs only. The installed volume snapshot capability and
end-to-end public KVM restore remain unverified and unadvertised.

SQLite v29 now reserves an independent sandbox, the original provider and
snapshot binding, new volume and lease identities, and the full quota in one
cold volume-restore transaction. The ordinary volume scheduler cannot
format or dispose of these reserved outputs. Only a complete original import
receipt commits all new backing references and mount leases. A real guest
mount acknowledgement is still required before the target or its operation
can become Running or Succeeded.

Terminating a target retires an undispatched group locally. If import may
have started, the original snapshot remains pinned and capacity remains
reserved. A late positive import is disposed of without booting a guest;
only exact member-wide collection frees the original reservation. A
cancelled operation keeps its outcome while this collection proceeds.
Successful outputs are independent managed volumes.

[Focused Linux verification](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-volume-restore-ledger-linux.json) passed
65 test executions, including transaction rollback
after a second lease insert is refused, durable restart, quota exclusivity,
positive mount gating and cancellation/collection. Formatting and strict
workspace Clippy passed. The provider replies in these tests are synthetic.
The authenticated native import and public worker route, installed capability
probe, and real KVM restore acceptance remain open.

The [public volume KVM gate](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-public-volume-focused-46371782863-archive.json)
passed all four groups on `665416b`. The original ext4 backing was dirty
while writable and clean after explicit stop; the read-only remount read the
original contents and rejected writes. Manager and worker restart, prepared
image artifact collection, and exact fixture/resource cleanup passed. This
gate did not exercise the new bound snapshot producer or restore.

Volume snapshot capture now commits the original native store UUID and the
complete mounted-group request hash in the same SQLite transaction that
grants first dispatch. A restarted Worker reconciles only that binding.
Missing or uncertain status keeps the source fenced unless an exclusive
unused-ID closure is observed. Ready requires the original publication,
all slot digests and release of the original source hold. Failed capture,
source release, and physical collection are tracked independently. A volume
snapshot can be deleted without destroying the original workload.

[Linux verification](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-volume-capture-worker-linux.json) passed
60 relevant tests, formatting and strict workspace
Clippy. The updated [KVM fixture preflight](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-volume-capture-worker-fixture-preflight.json)
does not prove the new authenticated capture and collection paths on real
hardware. Public restore allocation and the installation's capture/restore
capability probe are still required before advertising volume snapshots.

The [focused REST/KVM run](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-public-volume-focused-46368463937-archive.json)
passed the installed volume probe, REST provisioning, and prepared-image
read/write boot. The read-only remount timed out after the native generation
was collected. The report retained retries rather than the original start
error. Fixture and image collection both passed.

An explicit stop now commits native collection intent, then gives PID1 a
bounded chance to quiesce the original volume set before killing the VM.
The supervisor does not resume a paused VM or interfere with original
capture holds. Force collection still proceeds if quiescence is uncertain.
The next public KVM run checks the original disk's ext4 state before and after
stop, keeps first failures, and attempts the exact read-only remount.

[Local verification](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-clean-stop-linux.json) passes
29 relevant tests, format and strict workspace Clippy. The
[fixture preflight](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-clean-stop-fixture-preflight.json)
does not prove the actual Firecracker stop or read-only boot. Public snapshot
dispatch and restore remain outstanding.

A volume capture now has one durable native claim, regardless of whether
reservation or pre-reservation closure wins. The manager verifies the
original VM, attached volume set and protected store, and excludes an
original source hold before closing an unused ID. Existing reservations
retain their dispatch and quota; the closed ID cannot be reserved later.
The record survives manager replacement without allocating a snapshot disk.

[Local Linux verification](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-capture-closure-linux.json)
passes 7 focused tests, including actual native claim races, original
metadata reopening and orphan preservation, plus format and strict Clippy.
Windows checked the control and Firecracker targets. The full KVM fixture
[preflight](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-capture-closure-preflight.json) includes
the private manager exchange and same receipt after replacement. This is
still pending real KVM execution for the new source. Worker dispatch,
public capture and restore, and installed capability proof remain pending.

The [prepared-image REST gate](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-prepared-volume-46364722505-archive.json)
finished the 23 private KVM groups. The additional public manager then refused
its nested data root because the resulting Unix socket pathname was too long.
Its process and owned workflow images were collected, while final fixture
directory collection remained unconfirmed in that run.

The public manager now uses a short sibling directory within the same owned
fixture. The [Linux preflight](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-public-volume-socket-preflight-linux.json)
reproduces the old kernel refusal and actually binds the three new sockpaths
(105, 107, and 53 bytes), then verifies socket, directory and container
collection. The KVM runner checks its exact roots before building a runtime.
The workflow can run just the public prepared-volume lifecycle during
development. Stage acceptance retains the full workflow by default.

Volume snapshot publication now binds to the original sandbox handle and
complete observed attachment set. The native manager reads the same retained
publication after source release; it verifies all original object identities
and returns only the source-bound artifact IDs, sizes and digests. The store
atomically publishes the safe manifest, lifts the source fence and settles
the creation operation. Unknown dispatch and partial or substituted
evidence cannot release that fence.

[Local Linux verification](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-publication-linux.json)
passes 79 focused cases, format and strict workspace Clippy. The
SQLite restart case uses synthetic provider replies; it does not establish
native readiness. Windows compiled control and Firecracker targets. The
[KVM fixture preflight](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-publication-fixture-preflight.json)
adds original eight-object publication, partial-set refusal, source-absent
retention, and refusal after artifact collection. Its actual run is pending.

This increment does not enable the public VolumeSnapshot capability. The
worker still needs capture dispatch/reconciliation and unused-ID closure,
the restore admission and target mount path, and actual installed capability
evidence. M4-M6 remain open.

The [first REST volume gate](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-probe-46361874370-archive.json)
completed the 23 private KVM groups and verified cleanup. Its public fixture
stopped before starting the manager: it expected a format field that exists
on the upgrade response only. The corrected fixture checks the actual
initialization output and the format 2 marker on the owned store. The
[fixture preflight](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-prepared-image-volume-initialized-fixture-preflight.json)
is local evidence; the public lifecycle and prepared-image composition both
await a new real KVM result.

Prepared images can now boot with the exact admitted volume set. The worker
passes the authenticated image descriptor and the original volume attachments
to the native manager together. Recovery keeps both bindings on the same
generation and does not require the source image to remain available.

The [local composition increment](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-prepared-image-volume-linux.json)
passes 56 focused Linux tests, format and strict workspace Clippy. Windows
checked the control targets and both workflow binaries. The new
[fixture preflight](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-prepared-image-volume-fixture-preflight.json)
checks the entry point and shell syntax. Real composed boot, read-only
remount and restart after prepared-image collection await KVM acceptance.

The [corrected native cold restore run](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-snapshot-volume-api-46360062841-archive.json)
passed all 23 KVM groups on 9d60ff2 with 507 verified source inputs and
complete fixture collection. It closes the prior fixture cleanup gap.
Public volume lifecycle has its own in-flight run, 46361874370 on 65a02af.
Public volume snapshot and restore routes are still outstanding.

The native manager can advertise managed volumes only after an actual
local probe formats and mounts a uniquely owned volume, verifies a guest
write and read, and confirms the original VM, alias, lease and backing are
gone. Recovery closes the previous probe before starting another. Cached
evidence is tied to the installation, actual data mount and namespace,
store, boot and configuration, and collection is re-observed on reuse.

The [local probe increment](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-managed-volume-probe-linux.json)
passes 53 targeted Linux tests, format and strict workspace
Clippy. Windows checked all control targets. The
[24-case KVM fixture](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-snapshot-volume-probe-fixture-preflight.json)
adds an actual REST gateway and worker, protected native provider, original
probe cleanup, idempotent volume creation, writer conflict, fresh read-only
boot, worker restart and deferred backing deletion. Real public capability
acceptance still requires this gate. Prepared-image volume boot and the
public volume snapshot and restore routes remain outstanding.

Managed volume intents now use the authenticated worker and Firecracker
installation manager. The public schema accepts explicit volume IDs, validated
mount names and read-only modes. Admission commits the source volume leases
with the new sandbox in one transaction. The worker dispatches the original
creation, observes the complete mounted set before reporting Running, and
requires provider closure of each dispatched lease before reporting cleanup.
Volume deletion stops new admissions and waits for existing leases to close.
No public runtime has been advertised yet; it needs its own installation
probe and real gateway-to-KVM validation. Public volume snapshot routes and
prepared-image volume boot are not enabled by this increment.

[Local API and store checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-managed-volume-api-linux.json)
pass 26 targeted tests plus format and strict workspace Clippy.
The SQLite test verifies all-or-nothing admission, original dispatch identity,
rejection of partial observation, and closure before freeing the reservation.
Windows checked all control targets. The build leaves no owned container or
image.

The [earlier cold restore run](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-snapshot-restore-46357453420-archive.json)
recorded all 23 functional cases, including a new VM reading recovered data
after source resources were gone. The fixture used the wrong variable for its
owned foreign mount during final cleanup, so the job failed and directory
collection is unconfirmed. The fixture now retains its original mount guard
and a new exact-source KVM gate must confirm complete cleanup.

The private Firecracker restore can now import a complete snapshot into
fresh native volume identities. A shared read pin and exact content hashes
protect the immutable source during copying. Each independent target inode
has a durable receipt before publication. Target attachment admission requires
the committed full set; a lost partial operation cannot be copied again under
the old claim. A restored guest retains the captured ext4 UUID and mount
access mode, while fresh v1 volume references and their request digests stay
compatible with existing records.

[Exact Linux checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-snapshot-restore-linux.json)
pass 164 Firecracker library tests and strict workspace Clippy. The new
import test verifies independent backings, source snapshot collection before
target collection, reversed request refusal and RO lineage. The
[23-case KVM preflight](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-snapshot-restore-fixture-preflight.json)
also checks a new VM boot after collecting the source VM, original disks and
snapshot. Real restored boot, a public volume restore API and full M4
acceptance remain unverified.

The earlier [21-case KVM capture](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-snapshot-supervisor-46355134967-archive.json)
verified all 502 recorded inputs against commit `3e3362e`. The original VM
recovered after its manager died while paused and before publication. The lost
copy was never retried and the verified capture survived original VM removal.
The job checked the absence of all fixture resources. This capture evidence
does not include the new cold restore.

Private Firecracker volume snapshot capture now runs under a durable
supervisor hold. The manager pins the original VM and volume plan, freezes the
original guest filesystems, verifies VMM pause, copies through the verified
original mount descriptors, and confirms original thaw and guest readiness
before releasing the hold. Recovery never repeats a lost copy. If the source
is gone, closure requires physical collection of the original process, cgroups,
mounts and leases before recording source absence. Ready is not exposed while
the supervisor hold remains in the journal.

[Local Linux checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-snapshot-supervisor-linux.json)
pass 163 Firecracker library tests, formatting and strict workspace Clippy.
Windows checks all Firecracker targets. No owned image or container remains.
The [21-case fixture preflight](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-snapshot-supervisor-fixture-preflight.json)
includes a successful capture, manager death after pause and before publication,
and snapshot retention after VM removal. KVM capture and recovery, restore
boot, public volume snapshot capability and full M4 acceptance are unverified.

Native data snapshot objects now have a separate protected store. Admission
reserves the complete set and preserves a permanent operation claim. Exact
inode and content receipts precede any no-replace link, and all links precede
the captured phase. Reopening an interrupted publisher can verify the complete
original set, or permanently close a lost partial set with quota retained
through collection. Ready requires the original source thaw receipt. Shared
restore readers pin the set, verify copied bytes against the manifest and
produce independent inodes. Collection checks all original named identities
before unlink and keeps a tombstone for the spent ID.

[Local Linux evidence](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-snapshot-store-linux.json)
passes 163 Firecracker library tests and strict workspace Clippy,
including SIGKILL after the first and last link, exact source release, reader
pins, and preservation of a substituted file. Windows checks all Firecracker
targets. The local checks leave no owned image or container. The source
supervisor orchestration, guest restore boot, public capability and full M4
acceptance are still outstanding.

The original [18-case KVM run 46348409013](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-mount-46348409013-archive.json)
accepted the private guest freeze on source `e2f38a7`. Four writable
mounts froze and kept their backing digests stable while all four read-only
mounts remained attached with no freeze dispatch. A foreign thaw and a spent
capture were both refused. The original guest job wrote again to all four
backings on thaw; workload admission and exact VM, mount, lease and image
collection were observed. The immutable source matched 493 runtime inputs.
This hardware result predates the new copy engine below. Durable publication,
snapshot restore boot and combined M4 acceptance remain unverified.

A private volume snapshot now copies the complete frozen mount set from
the original native inode descriptors. The manifest binds the guest generation,
mount order, read-only modes, backing lineage, exact lengths and SHA-256. Copy
and restore use the same bounded sparse transfer as rootfs. Restore verifies
the independently pinned manifest and reads back every new object before
returning private, independent writable inodes for target publication. Dropping
an incomplete group leaves no named artifact. Ready publication and source
recovery remain the durable supervisor's next step.

[Local Linux verification](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-snapshot-copy-linux.json)
passes 160 Firecracker library tests, format and strict workspace Clippy,
including source substitution, corrupted restore, deadline and independent
copy cases. Windows checks all Firecracker targets. The
[Linux descriptor probe](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-snapshot-reopened-link.json)
verifies that a sealed read-only descriptor can be named once without overwrite
and cannot be republished after exact unlink. The local check leaves no owned
container or image. These checks do not establish a durable snapshot catalog,
actual guest volume restore, public capability or full M4 acceptance.

The private Firecracker guest control can now fence the original data mount
set for a volume-only capture. PID1 drains agent admission, freezes the
workload cgroup and freezes the verified writable ext4 mounts in boot slot
order. Read-only mounts are verified and receive no freeze ioctl. Receipts
bind the original generation and every mounted device. Recovery thaws the same
writable mounts in reverse order, preserves uncertain ownership, and prevents
the same operation from being captured again after release. A memory or rootfs
barrier cannot overlap this operation. The [pinned ext4 implementation](https://github.com/gregkh/linux/blob/v6.18.62/fs/ext4/super.c#L6025-L6078)
informs the barrier; it does not prove that a new mount mode will work.

[Local Linux evidence](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-snapshot-barrier-linux.json)
passes 198 Firecracker and guest-init tests, workspace format and strict
all-target Clippy checks, with no generated image or container. The two new
control receipt tests also pass on Windows. This increment does not yet have
physical guest freeze acceptance, and it has no snapshot object, restore,
public volume capability or combined M4 acceptance.

The [18-case hardware fixture preflight](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-barrier-fixture-local.json)
compiles the Linux probe and preserves the original 17 cases. Its added case
starts one writer on the four writable backing disks, observes successful
freezes on the original PID1 mount set, checks that the four digests stay
stable, and refuses a thaw from a different ID. It then thaws the original
mounts, confirms resumed writes by the same guest job, and collects that job
and VM. This fixture is only prepared locally until its original KVM run
reports the effects and positive cleanup.

M4 is accepted and its exact implementation revision `1dd6ccc` is on
`main`. The [combined stage run](https://github.com/mark0-cn/GoldenHoop/actions/runs/46451195398)
passed all 28 required jobs. Its [archived report](evidence/m4-stage-46451195398-report.json)
matches the merged revision and verifies the source fingerprints and
required collection evidence of all 91 reports. This covers the tested
Firecracker/KVM contracts and the retained Linux, gVisor, network and
S3 regressions. M5 cluster and M6 release acceptance remain open.

The [next combined M4 stage](https://github.com/mark0-cn/GoldenHoop/actions/runs/46440079094)
reached the sixth manager metadata cut. The test accepted the first pending
`manager.json` with that target, even while the preceding unready write
was passing through. It failed the ready check and confirmed fixture
collection. The test now reads the original tracee's exact, still pending
`renameat2` entry and verifies its pending file and actor before signaling.
[Replay of both real reports](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-metadata-rename-cut-replay.json)
identifies the intended write and refuses the preceding or completed one.
The focused KVM continuation gate must pass on the corrected fixture.

The [combined M4 stage](https://github.com/mark0-cn/GoldenHoop/actions/runs/46428542810)
verified 90 of 91 reports. The runc job hit its 45-minute deadline during
the public API suite, after taking 34 minutes to reach it. The missing
report and unconfirmed cleanup keep the stage unaccepted. Keep the Linux
container's root workspace checks and give the API suite a separate
deadline within a longer job budget, leaving time to verify collection
and upload reports. See [timing and verifier evidence](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-runtime-stage-timeout.json).

The [next continuation retest](https://github.com/mark0-cn/GoldenHoop/actions/runs/46418868581)
passed actual root collection, metadata recovery, and the guest barrier.
It reached managed snapshot capture, where the test rejected the native
checkpoint store's retryable lock response while observing the submitted
capture. The test now reads the same capture through the original source
handle under one deadline. It accepts the exact metadata lock response
and, until the first observation, the explicit absence of that intent.
It still requires verified Ready content and does not submit another
capture during observation. [Replay of the real response](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-managed-capture-inspection-repair.json)
passed; the corrected hardware continuation contract is still unverified.

All three network jobs in the [second combined stage](https://github.com/mark0-cn/GoldenHoop/actions/runs/46409999520)
passed. The [continuation retest](https://github.com/mark0-cn/GoldenHoop/actions/runs/46414566234)
stopped in VM root collection before reaching the guest barrier: Linux
returned `ESRCH` when an original process disappeared between opening and
reading its `/proc` stat file. The test now treats that result as process
absence while retaining PID start-time comparison, the timeout, and the
separate cgroup and root collection checks. A [local Linux reproduction](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-proc-observation-repair.json)
confirmed the real kernel error and the corrected behavior. The hardware
continuation gate still requires a passing run.

The second stage's gVisor job reached a redundant workspace run in the
kernel fixture image and hit the same stale stop test. The fixture
build now follows the existing workspace validation switch. The
runtime workflow still builds the real kernel peer and runs the
actual IPC contract for both runtimes.

The [second stage's continuation job](https://github.com/mark0-cn/GoldenHoop/actions/runs/46409999520/job/141818141675)
reached the real guest barrier and failed an old membership assertion.
The [same-stage task fixture](https://github.com/mark0-cn/GoldenHoop/actions/runs/46409999520)
observed three original tasks under distinct execution cgroups and
confirmed collection. The barrier fixture now submits its own execution
ID and requires that ID's exact child cgroup. It still verifies the
independent control PID and the aggregate task limit. A new targeted
continuation run must confirm the rest of the real barrier and restore
contract.

The [second stage's full KVM volume job](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-volume-v2-46409999520-archive.json)
passed the native and public contracts with complete collection and 523
matching source inputs. Two Linux software jobs instead failed on the
same stale stop test fixture. It now uses the exact production lock-busy
error and also verifies that an unrelated retryable backend error does
not enter the lock wait. The [targeted Linux test](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-volume-stop-fixture-repair.json)
passed. The production code for this test-only correction is unchanged.

The [full volume KVM retest](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-volume-full-46405521080-archive.json)
passed 24 native and seven public cases on `0efb813`. It observed a live
worker read under the original quota lock with the public sandbox still
Running, independent writable and read-only restored guests, and complete
collection. The verifier matched all 523 captured source inputs against
Git. This is readiness evidence for another combined stage run.

The first combined run timed out in the host packet-filter and gVisor
jobs after they built images with full Rust workspace checks. The
[stage workflow](m4-stage-acceptance.md) retains the host software matrix
and the runc container workspace checks, and removes duplicate workspace
checks from the stage's other runtime, network and S3 image builds.
It keeps their separate real-backend requirements and evidence collection.

The [first stage report](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-stage-46399553688-report.json)
verified 71 of 91 required reports and recorded a failed aggregate
download. The collector now excludes separate Docker build records;
the required stage report set and its verification remain unchanged.

The [focused public KVM run 46396800912](https://github.com/mark0-cn/GoldenHoop/actions/runs/46396800912)
passed seven public groups and completed collection on `ce5568c`. The
[same-source stage run 46399553688](https://github.com/mark0-cn/GoldenHoop/actions/runs/46399553688)
then exposed several kinds of failure. It is not acceptance evidence.

The Windows stack overflow reproduced locally in the startup cancellation
test. Boxing the worker future let all 56 control library tests pass with
strict lint checks. Two Linux rootfs publication and recovery tests also
passed in an offline build with the bounded producer deadline adjusted for
the observed hosted slowdown. Both native memory fixtures now retry only
the original capture read on the confirmed metadata-lock response; the
configured rootfs and memory probes are allowed to report capabilities
that their actual checks verified.

The combined KVM fixture refused a command right after a read-only volume
restore, while native metadata reads could return a temporary busy
response. The worker now preserves the last confirmed state on that
specific status read, and the hardware contract requires an actual worker
observation and an unchanged public state while holding the original
lock. The task fixture waits for dispatch via the execution API before
reading guest marker files. An exact Maven fixture cache hit now makes
the two relevant workflows build with Maven offline. The candidate still
requires real backend validation and combined stage acceptance.

The [second public KVM run](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-volume-snapshot-hardware-receipts.json)
passed the installed probe and independent read-write restore. The original
live writer encountered a busy store lock during a supervisor status read.
The old handler changed the VM phase to Unknown and collected it without
normal shutdown, leaving ext4 unable to boot read-only. The fixture and its
backings were collected; the remaining public restore coverage is unverified.

A busy native metadata read before a lifecycle effect now yields a retryable
response while preserving the original VM. An explicit stop gives its
original mount read one bounded retry interval before requesting guest
quiescence. Changed identity and uncertain post-effect replies keep the
existing fencing behavior. The next [KVM fixture](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-volume-metadata-contention-fixture-preflight.json)
holds the exact owned quota lock and confirms that the same writer survives,
then checks clean stop and both public restore modes. The
[focused Linux evidence](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-volume-metadata-contention-linux.json)
also checks bounded retry and refusal of a changed mount identity.

The [M4 stage acceptance workflow](m4-stage-acceptance.md) now calls the
software, retained backend and required Firecracker contracts from one
commit. Its verifier expects 28 jobs and 91 reports, checks source
fingerprints against Git blobs and requires runtime collection evidence.
The workflow is prepared; a focused public KVM pass is required before the
full stage run can supply acceptance evidence.

The [native bound-restore KVM run](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-volume-snapshot-hardware-receipts.json)
passed 24 groups and completed collection. The first public run reached
the point where its installed probe had imported the snapshot, then could
not start a second VM under the fixture's memory and rootfs budgets. It
collected both original backings, the snapshot, and the fixture.

The installed probe now releases the source VM before starting the restored
VM. It measures the original detached disk before and after the restored
guest writes to its copy. The public fixture budgets two live rootfs
instances because it deliberately tests both workloads running together.
A named-volume boot can require the installed snapshot capability when its
probe has passed.

An unsettled create can now ask the authenticated manager about physical
collection of its original generation. Request, expiry, selected image and
mount identities must agree. An absent lookup or an unclassified error
leaves collection unconfirmed. An observed startup failure retains its
result through cleanup retries until its original VM and leases are closed.

[Focused Linux validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-volume-snapshot-boot-closure-linux.json)
and [public KVM fixture preflight](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-volume-snapshot-boot-closure-fixture-preflight.json)
cover this increment. The new public hardware gate and combined M4 stage
acceptance remain pending.

The Firecracker installation now checks volume snapshot readiness before
advertising it. The probe writes a nonce to an owned guest disk, captures and
restores it, changes the restored copy, and rereads the unchanged source.
It records the original capture, restore, volume and lease identities before
issuing side effects. Restart recovers incomplete probes first. A cached
success must match the current configuration and the original stores, and
the manager must recheck the exact cleanup of both VMs and all three disks.

[Focused Linux validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-installed-volume-snapshot-probe-linux.json)
passed 57 test executions on 512 exact inputs; workspace Clippy, formatting
and schema export comparison passed. The
[public KVM fixture preflight](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-installed-volume-snapshot-probe-fixture-preflight.json)
checks the fixture and its case plan. The installed probe and authenticated
read-write and read-only restore on hardware are pending this gate.

Volume snapshot restoration now calls the authenticated Firecracker manager.
It verifies the original snapshot publication and destination store, spends
one import permit, and reconciles under the original binding after a lost
reply. Under the destination quota lock, an unused restore is permanently
closed at the same name the producer must claim. Its output IDs remain in
history, so neither a delayed import nor the blank-volume formatter can
adopt them. A missing lookup, replaced store or unowned disk proves nothing.
A failed original import requires freshly observed absence and closed leases
for the complete group before SQL releases resources.

The Worker boots only after recording all original import references and
leases. The successful restoration response returns the newly mounted volume
IDs, names and read-only settings; rootfs and memory responses are unchanged.
Cancellation retains the original import and disposes of any late outputs.

[Focused Linux validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-volume-bound-restore-linux.json) passed
57 test executions, including root-owned file tests
for fail-closed import, refusal replay, orphan preservation and collection.
The Worker restart test uses synthetic native replies. Strict workspace
Clippy, formatting and schema export comparison passed.
The [hardware fixture preflight](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-volume-bound-restore-fixture-preflight.json) covers
the planned inputs only. The installed volume snapshot capability and
end-to-end public KVM restore remain unverified and unadvertised.

SQLite v29 now reserves an independent sandbox, the original provider and
snapshot binding, new volume and lease identities, and the full quota in one
cold volume-restore transaction. The ordinary volume scheduler cannot
format or dispose of these reserved outputs. Only a complete original import
receipt commits all new backing references and mount leases. A real guest
mount acknowledgement is still required before the target or its operation
can become Running or Succeeded.

Terminating a target retires an undispatched group locally. If import may
have started, the original snapshot remains pinned and capacity remains
reserved. A late positive import is disposed of without booting a guest;
only exact member-wide collection frees the original reservation. A
cancelled operation keeps its outcome while this collection proceeds.
Successful outputs are independent managed volumes.

[Focused Linux verification](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-volume-restore-ledger-linux.json) passed
65 test executions, including transaction rollback
after a second lease insert is refused, durable restart, quota exclusivity,
positive mount gating and cancellation/collection. Formatting and strict
workspace Clippy passed. The provider replies in these tests are synthetic.
The authenticated native import and public worker route, installed capability
probe, and real KVM restore acceptance remain open.

The [public volume KVM gate](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-public-volume-focused-46371782863-archive.json)
passed all four groups on `665416b`. The original ext4 backing was dirty
while writable and clean after explicit stop; the read-only remount read the
original contents and rejected writes. Manager and worker restart, prepared
image artifact collection, and exact fixture/resource cleanup passed. This
gate did not exercise the new bound snapshot producer or restore.

Volume snapshot capture now commits the original native store UUID and the
complete mounted-group request hash in the same SQLite transaction that
grants first dispatch. A restarted Worker reconciles only that binding.
Missing or uncertain status keeps the source fenced unless an exclusive
unused-ID closure is observed. Ready requires the original publication,
all slot digests and release of the original source hold. Failed capture,
source release, and physical collection are tracked independently. A volume
snapshot can be deleted without destroying the original workload.

[Linux verification](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-volume-capture-worker-linux.json) passed
60 relevant tests, formatting and strict workspace
Clippy. The updated [KVM fixture preflight](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-volume-capture-worker-fixture-preflight.json)
does not prove the new authenticated capture and collection paths on real
hardware. Public restore allocation and the installation's capture/restore
capability probe are still required before advertising volume snapshots.

The [focused REST/KVM run](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-public-volume-focused-46368463937-archive.json)
passed the installed volume probe, REST provisioning, and prepared-image
read/write boot. The read-only remount timed out after the native generation
was collected. The report retained retries rather than the original start
error. Fixture and image collection both passed.

An explicit stop now commits native collection intent, then gives PID1 a
bounded chance to quiesce the original volume set before killing the VM.
The supervisor does not resume a paused VM or interfere with original
capture holds. Force collection still proceeds if quiescence is uncertain.
The next public KVM run checks the original disk's ext4 state before and after
stop, keeps first failures, and attempts the exact read-only remount.

[Local verification](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-clean-stop-linux.json) passes
29 relevant tests, format and strict workspace Clippy. The
[fixture preflight](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-clean-stop-fixture-preflight.json)
does not prove the actual Firecracker stop or read-only boot. Public snapshot
dispatch and restore remain outstanding.

A volume capture now has one durable native claim, regardless of whether
reservation or pre-reservation closure wins. The manager verifies the
original VM, attached volume set and protected store, and excludes an
original source hold before closing an unused ID. Existing reservations
retain their dispatch and quota; the closed ID cannot be reserved later.
The record survives manager replacement without allocating a snapshot disk.

[Local Linux verification](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-capture-closure-linux.json)
passes 7 focused tests, including actual native claim races, original
metadata reopening and orphan preservation, plus format and strict Clippy.
Windows checked the control and Firecracker targets. The full KVM fixture
[preflight](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-capture-closure-preflight.json) includes
the private manager exchange and same receipt after replacement. This is
still pending real KVM execution for the new source. Worker dispatch,
public capture and restore, and installed capability proof remain pending.

The [prepared-image REST gate](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-prepared-volume-46364722505-archive.json)
finished the 23 private KVM groups. The additional public manager then refused
its nested data root because the resulting Unix socket pathname was too long.
Its process and owned workflow images were collected, while final fixture
directory collection remained unconfirmed in that run.

The public manager now uses a short sibling directory within the same owned
fixture. The [Linux preflight](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-public-volume-socket-preflight-linux.json)
reproduces the old kernel refusal and actually binds the three new sockpaths
(105, 107, and 53 bytes), then verifies socket, directory and container
collection. The KVM runner checks its exact roots before building a runtime.
The workflow can run just the public prepared-volume lifecycle during
development. Stage acceptance retains the full workflow by default.

Volume snapshot publication now binds to the original sandbox handle and
complete observed attachment set. The native manager reads the same retained
publication after source release; it verifies all original object identities
and returns only the source-bound artifact IDs, sizes and digests. The store
atomically publishes the safe manifest, lifts the source fence and settles
the creation operation. Unknown dispatch and partial or substituted
evidence cannot release that fence.

[Local Linux verification](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-publication-linux.json)
passes 79 focused cases, format and strict workspace Clippy. The
SQLite restart case uses synthetic provider replies; it does not establish
native readiness. Windows compiled control and Firecracker targets. The
[KVM fixture preflight](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-publication-fixture-preflight.json)
adds original eight-object publication, partial-set refusal, source-absent
retention, and refusal after artifact collection. Its actual run is pending.

This increment does not enable the public VolumeSnapshot capability. The
worker still needs capture dispatch/reconciliation and unused-ID closure,
the restore admission and target mount path, and actual installed capability
evidence. M4-M6 remain open.

The [first REST volume gate](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-probe-46361874370-archive.json)
completed the 23 private KVM groups and verified cleanup. Its public fixture
stopped before starting the manager: it expected a format field that exists
on the upgrade response only. The corrected fixture checks the actual
initialization output and the format 2 marker on the owned store. The
[fixture preflight](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-prepared-image-volume-initialized-fixture-preflight.json)
is local evidence; the public lifecycle and prepared-image composition both
await a new real KVM result.

Prepared images can now boot with the exact admitted volume set. The worker
passes the authenticated image descriptor and the original volume attachments
to the native manager together. Recovery keeps both bindings on the same
generation and does not require the source image to remain available.

The [local composition increment](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-prepared-image-volume-linux.json)
passes 56 focused Linux tests, format and strict workspace Clippy. Windows
checked the control targets and both workflow binaries. The new
[fixture preflight](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-prepared-image-volume-fixture-preflight.json)
checks the entry point and shell syntax. Real composed boot, read-only
remount and restart after prepared-image collection await KVM acceptance.

The [corrected native cold restore run](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-snapshot-volume-api-46360062841-archive.json)
passed all 23 KVM groups on 9d60ff2 with 507 verified source inputs and
complete fixture collection. It closes the prior fixture cleanup gap.
Public volume lifecycle has its own in-flight run, 46361874370 on 65a02af.
Public volume snapshot and restore routes are still outstanding.

The native manager can advertise managed volumes only after an actual
local probe formats and mounts a uniquely owned volume, verifies a guest
write and read, and confirms the original VM, alias, lease and backing are
gone. Recovery closes the previous probe before starting another. Cached
evidence is tied to the installation, actual data mount and namespace,
store, boot and configuration, and collection is re-observed on reuse.

The [local probe increment](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-managed-volume-probe-linux.json)
passes 53 targeted Linux tests, format and strict workspace
Clippy. Windows checked all control targets. The
[24-case KVM fixture](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-snapshot-volume-probe-fixture-preflight.json)
adds an actual REST gateway and worker, protected native provider, original
probe cleanup, idempotent volume creation, writer conflict, fresh read-only
boot, worker restart and deferred backing deletion. Real public capability
acceptance still requires this gate. Prepared-image volume boot and the
public volume snapshot and restore routes remain outstanding.

Managed volume intents now use the authenticated worker and Firecracker
installation manager. The public schema accepts explicit volume IDs, validated
mount names and read-only modes. Admission commits the source volume leases
with the new sandbox in one transaction. The worker dispatches the original
creation, observes the complete mounted set before reporting Running, and
requires provider closure of each dispatched lease before reporting cleanup.
Volume deletion stops new admissions and waits for existing leases to close.
No public runtime has been advertised yet; it needs its own installation
probe and real gateway-to-KVM validation. Public volume snapshot routes and
prepared-image volume boot are not enabled by this increment.

[Local API and store checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-managed-volume-api-linux.json)
pass 26 targeted tests plus format and strict workspace Clippy.
The SQLite test verifies all-or-nothing admission, original dispatch identity,
rejection of partial observation, and closure before freeing the reservation.
Windows checked all control targets. The build leaves no owned container or
image.

The [earlier cold restore run](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-snapshot-restore-46357453420-archive.json)
recorded all 23 functional cases, including a new VM reading recovered data
after source resources were gone. The fixture used the wrong variable for its
owned foreign mount during final cleanup, so the job failed and directory
collection is unconfirmed. The fixture now retains its original mount guard
and a new exact-source KVM gate must confirm complete cleanup.

The private Firecracker restore can now import a complete snapshot into
fresh native volume identities. A shared read pin and exact content hashes
protect the immutable source during copying. Each independent target inode
has a durable receipt before publication. Target attachment admission requires
the committed full set; a lost partial operation cannot be copied again under
the old claim. A restored guest retains the captured ext4 UUID and mount
access mode, while fresh v1 volume references and their request digests stay
compatible with existing records.

[Exact Linux checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-snapshot-restore-linux.json)
pass 164 Firecracker library tests and strict workspace Clippy. The new
import test verifies independent backings, source snapshot collection before
target collection, reversed request refusal and RO lineage. The
[23-case KVM preflight](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-snapshot-restore-fixture-preflight.json)
also checks a new VM boot after collecting the source VM, original disks and
snapshot. Real restored boot, a public volume restore API and full M4
acceptance remain unverified.

The earlier [21-case KVM capture](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-snapshot-supervisor-46355134967-archive.json)
verified all 502 recorded inputs against commit `3e3362e`. The original VM
recovered after its manager died while paused and before publication. The lost
copy was never retried and the verified capture survived original VM removal.
The job checked the absence of all fixture resources. This capture evidence
does not include the new cold restore.

Private Firecracker volume snapshot capture now runs under a durable
supervisor hold. The manager pins the original VM and volume plan, freezes the
original guest filesystems, verifies VMM pause, copies through the verified
original mount descriptors, and confirms original thaw and guest readiness
before releasing the hold. Recovery never repeats a lost copy. If the source
is gone, closure requires physical collection of the original process, cgroups,
mounts and leases before recording source absence. Ready is not exposed while
the supervisor hold remains in the journal.

[Local Linux checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-snapshot-supervisor-linux.json)
pass 163 Firecracker library tests, formatting and strict workspace Clippy.
Windows checks all Firecracker targets. No owned image or container remains.
The [21-case fixture preflight](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-snapshot-supervisor-fixture-preflight.json)
includes a successful capture, manager death after pause and before publication,
and snapshot retention after VM removal. KVM capture and recovery, restore
boot, public volume snapshot capability and full M4 acceptance are unverified.

Native data snapshot objects now have a separate protected store. Admission
reserves the complete set and preserves a permanent operation claim. Exact
inode and content receipts precede any no-replace link, and all links precede
the captured phase. Reopening an interrupted publisher can verify the complete
original set, or permanently close a lost partial set with quota retained
through collection. Ready requires the original source thaw receipt. Shared
restore readers pin the set, verify copied bytes against the manifest and
produce independent inodes. Collection checks all original named identities
before unlink and keeps a tombstone for the spent ID.

[Local Linux evidence](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-snapshot-store-linux.json)
passes 163 Firecracker library tests and strict workspace Clippy,
including SIGKILL after the first and last link, exact source release, reader
pins, and preservation of a substituted file. Windows checks all Firecracker
targets. The local checks leave no owned image or container. The source
supervisor orchestration, guest restore boot, public capability and full M4
acceptance are still outstanding.

The original [18-case KVM run 46348409013](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-mount-46348409013-archive.json)
accepted the private guest freeze on source `e2f38a7`. Four writable
mounts froze and kept their backing digests stable while all four read-only
mounts remained attached with no freeze dispatch. A foreign thaw and a spent
capture were both refused. The original guest job wrote again to all four
backings on thaw; workload admission and exact VM, mount, lease and image
collection were observed. The immutable source matched 493 runtime inputs.
This hardware result predates the new copy engine below. Durable publication,
snapshot restore boot and combined M4 acceptance remain unverified.

A private volume snapshot now copies the complete frozen mount set from
the original native inode descriptors. The manifest binds the guest generation,
mount order, read-only modes, backing lineage, exact lengths and SHA-256. Copy
and restore use the same bounded sparse transfer as rootfs. Restore verifies
the independently pinned manifest and reads back every new object before
returning private, independent writable inodes for target publication. Dropping
an incomplete group leaves no named artifact. Ready publication and source
recovery remain the durable supervisor's next step.

[Local Linux verification](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-snapshot-copy-linux.json)
passes 160 Firecracker library tests, format and strict workspace Clippy,
including source substitution, corrupted restore, deadline and independent
copy cases. Windows checks all Firecracker targets. The
[Linux descriptor probe](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-snapshot-reopened-link.json)
verifies that a sealed read-only descriptor can be named once without overwrite
and cannot be republished after exact unlink. The local check leaves no owned
container or image. These checks do not establish a durable snapshot catalog,
actual guest volume restore, public capability or full M4 acceptance.

The private Firecracker guest control can now fence the original data mount
set for a volume-only capture. PID1 drains agent admission, freezes the
workload cgroup and freezes the verified writable ext4 mounts in boot slot
order. Read-only mounts are verified and receive no freeze ioctl. Receipts
bind the original generation and every mounted device. Recovery thaws the same
writable mounts in reverse order, preserves uncertain ownership, and prevents
the same operation from being captured again after release. A memory or rootfs
barrier cannot overlap this operation. The [pinned ext4 implementation](https://github.com/gregkh/linux/blob/v6.18.62/fs/ext4/super.c#L6025-L6078)
informs the barrier; it does not prove that a new mount mode will work.

[Local Linux evidence](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-snapshot-barrier-linux.json)
passes 198 Firecracker and guest-init tests, workspace format and strict
all-target Clippy checks, with no generated image or container. The two new
control receipt tests also pass on Windows. This increment does not yet have
physical guest freeze acceptance, and it has no snapshot object, restore,
public volume capability or combined M4 acceptance.

The [18-case hardware fixture preflight](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-barrier-fixture-local.json)
compiles the Linux probe and preserves the original 17 cases. Its added case
starts one writer on the four writable backing disks, observes successful
freezes on the original PID1 mount set, checks that the four digests stay
stable, and refuses a thaw from a different ID. It then thaws the original
mounts, confirms resumed writes by the same guest job, and collects that job
and VM. This fixture is only prepared locally until its original KVM run
reports the effects and positive cleanup.

Configured Firecracker volumes pass all 17 original hardware cases
in [KVM run 46344941241](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-mount-46344941241-archive.json), with Complete collection and
[full CI 46342352696](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-mount-ci-46342352696.json). Eight 48-byte names boot with
four read-write and four read-only mounts. The guest observes
1455 command-line bytes, including a 895-byte volume plan.
The original format-1 producer, refusal at an open lease,
settled upgrade, preserved backing bytes and original lease history are verified.
The [acceptance record](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-mount-migration-kvm-acceptance.json) covers the tested profile.
Volume snapshots, public volume operations and combined M4 through M6 remain required.

The 17-case native volume fixture builds the old format-1 producer from
the [accepted original runtime source](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-46272720630-archive.json).
It uses the old producer to format the first two volumes and reserve a real
lease. It verifies refusal before an explicit upgrade and refusal with that
lease open. After closing it, the fixture checks the original quota lock,
backing inodes, whole-disk digests, volume references and closed lease history.
The same upgraded backings are used for actual guest I/O and physical cleanup.

The [local migration fixture check](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-mount-migration-local.json)
uses distinct Cargo target directories after a shared-directory check returned
an identical binary for both revisions. It compiles and runs both original
programs, verifies the format switch and independent binary hashes, and
collects the temporary source tree and original fixture directory. The full
runsc/KVM migration proof requires the separate hardware gate.

Configured Firecracker volumes pass all 15 original hardware cases
in [KVM run 46342456955](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-mount-46342456955-archive.json), with Complete collection and
[full CI 46342352696](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-mount-ci-46342352696.json). Eight 48-byte names boot with
four read-write and four read-only mounts. The guest observes
1455 command-line bytes, including a 895-byte volume plan.
The [acceptance record](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-mount-cmdline-kvm-acceptance.json) covers the tested profile.
Volume snapshots, public volume operations and combined M4 through M6 remain required.

The pinned [Firecracker x86 layout](https://github.com/firecracker-microvm/firecracker/blob/eaf83bb718a559d324613d566eaf776b31a62340/src/vmm/src/arch/x86_64/layout.rs#L14-L17)
allows a 2,048-byte kernel command line. The previous base64 JSON plan
exceeded that limit for eight permitted long names. The compact versioned
argument leaves space for Firecracker's root and virtio MMIO arguments. The
guest accepts the old canonical encoding and keeps the same durable plan
and control report schema.

[Local Linux validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-mount-cmdline-local.json)
passes 35 focused Rust tests plus workspace formatting and strict all-target
Clippy. It covers all eight maximum-length names and maximum volume sizes,
legacy decoding and slot validation. The build only wrote reusable cache,
and its owned image and container inventories are empty. The 15-group KVM
fixture adds eight actual mounted filesystems, four of each access mode,
guest command-line measurements and original VM and lease collection.
Complete CI and that original hardware run are still required.

Configured private native volume boot is accepted for the tested Firecracker
profile. [Complete CI 46340623487](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-mount-ci-46340623487.json) passes 1,154 Rust
and 86 SDK tests on 508 exact inputs. [KVM run 46340719735](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-mount-46340719735-archive.json)
passes all 14 cases on 490 exact inputs with Complete collection. The original
VMs boot with writable and read-only filesystems, preserve data across a fresh
VM, and recover across manager or supervisor loss. The collector preserves a
replacement mount and verifies absence of its own process, cgroups, mounts,
leases, backings and images. The tested installation has an independently
held private mount namespace. [Scoped acceptance](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-mount-configured-kvm-acceptance.json)
records the remaining legacy, fault, snapshot, public volume and milestone
gates.

The [original KVM run 46338360948](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-mount-46338360948-archive.json)
passes real formatter backing creation and proves that a shared destination is
refused before alias or lease publication. A private destination reaches the
running Firecracker 1.18.0 API. Its first data-drive request returns `InvalidID`
for the hyphenated resource ID. The VMM, supervisor, their cgroups, named
mounts, attachment leases and backings are collected. The original failure
report records Complete cleanup, and the workflow collects both owned images.

The [pinned drive parser](https://github.com/firecracker-microvm/firecracker/blob/eaf83bb718a559d324613d566eaf776b31a62340/src/firecracker/src/api_server/request/drive.rs#L9-L33)
requires the route ID to match the request body and uses the
[resource ID validator](https://github.com/firecracker-microvm/firecracker/blob/eaf83bb718a559d324613d566eaf776b31a62340/src/firecracker/src/api_server/parsed_request.rs#L324-L337).
The model now generates bounded `gh_volume_N` IDs, and the HTTP client derives
each route from that same ID. The Unix socket test covers all eight slots,
distinct IDs, route/body agreement, disk paths, and read-only modes. Hardware
guest access and recovery require a fresh KVM run.

[Linux validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-mount-drive-id-linux-final.json)
passes 672 Rust tests, workspace formatting, and strict all-target Clippy.
[Windows validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-mount-drive-id-windows-final.json)
passes workspace formatting, strict Clippy, 448 Rust and 43 SDK tests.
Complete CI must also run the unchanged Windows TLS case omitted from the
local check. The [owned test image](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-mount-drive-id-final-check-image-collection.json)
is physically absent.

Original [KVM run 46336190350](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-mount-46336190350-archive.json)
does not reach the shared-destination refusal: its new nested fixture data root
exceeds the existing native Unix-socket path bound, so the manager exits before
becoming ready. One formatting group passes; unknown cleanup and the original
raw report remain preserved. Both exact guest/formatter images are collected.
The fixture now uses the equally short sibling data roots `d` and `s`, binds
all three real VM socket paths for each root before manager startup, then
closes/unlinks the original sockets and removes only its empty preflight
directories. This fixture-only correction does not change any of the 508
accepted product inputs or the 14 required runtime cases. A new source-bound
original gate is required; the prior failure is not replaced or accepted.

[Local Linux validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-mount-socket-fixture-local.json)
passes eight cases, including successful actual binds of all six short-root VM
sockets (105/107/53 pathname bytes per root), rejection of the original long
path, and positive socket/directory/container collection. All 508 product inputs
still match complete CI 46336102162 exactly. No new Rust/SDK code or complete-CI
criteria are changed; repeating that same product regression is unnecessary
for this fixture-only correction. The new KVM gate must still validate the
changed fixture and all 14 actual cases.

Private-destination source efa2ce8 passes original
[complete CI 46336102162](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-mount-ci-46336102162.json): 1,153 Rust / 86 SDK tests,
unchanged Windows/Linux formatting, strict all-target Clippy and static guest/musl
checks on 508 Git-exact product inputs. The original TLS test passes unchanged.
[Software acceptance](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-mount-private-software-acceptance.json) accepts this software only.
Original 14-group [KVM run 46336190350](https://github.com/mark0-cn/GoldenHoop/actions/runs/46336190350)
is dispatched exactly once and remains a separate acceptance gate. Actual guest
access/recovery, private named mounts and physical collection remain unverified.
No public volume capability or full M4 acceptance is added. Legacy upgrade,
all fault cuts, coordinated snapshots, public volumes, M5 and full M6 including
durable namespace installation/recovery remain required. Earlier pending-CI
wording below records the prior state only.

The original diagnostic
[KVM run 46292839726](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-mount-46292839726-archive.json)
confirms the first-create failure: the runner root is shared, and the private
detached alias tree becomes shared when published under it. The original
supervisor reports `native alias mount propagation differs`; ordinary physical
collection is then correctly unconfirmed and leases remain open. One formatting
group passed, cleanup remains unknown, and the untouched raw report is retained.
[Complete CI 46292688840](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-mount-ci-46292688840.json)
passes all 1,153 Rust / 86 SDK tests on 508 exact inputs. The
[local two-parent kernel experiment](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-mount-propagation-local.json)
reproduces this behavior with empty tmpfs mounts and proves all its mounts,
temporary directories and exact owned container are collected.

The producer now refuses a nonprivate destination before any alias journal,
attachment claim or named publication, and checks again immediately before the
move. It never changes the host's propagation. The distinct hardware fixture
uses its own independently held private mount namespace and adds an actual
shared-destination rejection/physical-collection group before the original KVM
boot/access/recovery cases. Software checks and the new 14-group KVM gate are
still required for this change. Public volumes, coordinated snapshots, full M4
and M5-M6 remain unaccepted. Durable installation namespace ownership/recovery
must still be implemented and accepted in M6; the hardware fixture does not
replace that requirement.

The frozen private-destination software checks pass
[Windows](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-mount-private-windows-final.json)
(448 Rust / 43 SDK; the previously timed-out local TLS case remains an explicit
omission pending its unchanged complete-CI execution) and
[Linux](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-mount-private-linux-final.json)
(671 Rust, complete workspace). Both pass workspace formatting and strict
all-target Clippy on the same 508 inputs. The exact
[owned check image is collected](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-mount-private-final-check-image-collection.json).
The [frozen diagnostic fixture check](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-mount-private-fixture-frozen.json)
passes six read/failure-boundary cases and proves exact container collection;
the [14-group preflight](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-mount-fixture-preflight.json)
only validates fixture syntax/CLI/source binding. It does not establish a KVM
result. Complete unchanged CI and the distinct actual gate remain required.

Configured-volume source 348d170 passes complete
[CI 46290369051](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-mount-ci-46290369051.json), including
1,153 Rust / 86 SDK tests on the same 508 product inputs. Its original
[KVM run 46290545810](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-mount-46290545810-archive.json)
passes actual runsc formatting, then fails the first VM creation and times out
draining the manager. Both backing collections correctly remain refused while
metadata is busy. The original one-group raw failure and unknown cleanup are
preserved; exact owned guest/formatter image removal succeeded. Actual named
mounts, guest access and physical VM collection are still unverified.

The fixture now saves creation intent before dispatch and captures bounded,
read-only VM journals, supervisor logs, native alias/lease metadata, manager
thread wait sites and destination mount propagation at operation failure and
after every drain attempt, including a timeout. Diagnostic reads refuse
symlinks and nonregular files. No production metadata, runtime or acceptance
criteria are changed. Workspace-crate caching uses a new cache namespace to
reduce repeated release compilation during fixture-only diagnosis; the actual
source-bound build still runs. These diagnostic changes require fixture checks
and a distinct new KVM run; neither failed original is rerun or accepted.

The [local Linux diagnostic check](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-mount-diagnostics-local.json)
passes six failure/read-boundary cases, preserves the original metadata and
proves exact container removal plus an empty owner inventory. It does not
validate runsc, KVM or production volume operations. Upstream
[Firecracker v1.18 jailer](https://github.com/firecracker-microvm/firecracker/blob/v1.18.0/src/jailer/src/chroot.rs)
creates its own mount namespace and changes propagation before pivoting;
[Linux v6.8 attachment logic](https://github.com/torvalds/linux/blob/v6.8/fs/namespace.c#L2206-L2218)
can make a moved tree shared under a shared destination. This motivates fresh
destination observations, but does not yet establish this run's root cause.
The [Rust cache action inputs](https://github.com/Swatinem/rust-cache/blob/v2/action.yml)
confirm that workspace crates are excluded by default; the new cache setting
retains those artifacts while Cargo still checks and builds the source.

Original configured-volume KVM run
[46288448870](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-mount-46288448870-archive.json) fails before
the first volume case: the new inventory fixture omitted CPU quota/period, so
the strict host-envelope observer correctly rejected `cpu.max=max`. Its cleanup
also depended on that observer succeeding. The original raw report remains
unchanged with zero passed groups and unknown cleanup; no KVM result is inferred.

The fixture now uses the same finite CPU envelope as the accepted native backing
gate, captures original host identity before checking limits, and retains the
creator-returned container ID for failure collection. A
[local development Docker check](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-mount-inventory-fixture-local.json)
reproduces the missing-CPU rejection, accepts the corrected envelope, and proves
original target process/cgroup absence and exact container removal in both cases.
Its scope is fixture validation only; runsc/KVM remain unverified. Production
Rust and all 508 complete-CI inputs are unchanged. A new source-bound KVM gate
is required after this tested fixture correction; the failed original is not
replaced or accepted.

Configured native volume boot source d6236f8 passes original
[complete CI 46287568327](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-mount-ci-46287568327.json): 1,153 Rust / 86 SDK
tests, unchanged Windows/Linux formatting, strict all-target Clippy and static
guest/musl checks on 508 Git-exact product inputs. The original TLS case passes
unchanged; its earlier local timeout and scoped omission remain preserved.
[Software acceptance](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-mount-software-acceptance.json)
accepts this software only. The separate 13-group KVM gate has not been dispatched.
Actual named mounts, guest data access/recovery and physical collection remain
unverified. Public volumes, coordinated volume snapshots/restores, combined M4
and M5-M6 remain required. Older pending CI wording below is historical only.

The next [configured native data-volume boot](native-volume-boots.md) candidate
connects format-2 stores, generation-owned attachment claims, anonymous sealed
mount trees, receipt-bound jail aliases, fixed VMM drives and serial/UUID/capacity
checked guest PID1 mounts to the native VM lifecycle. Recovery checks fresh
mount IDs and original lease state. VM/process/cgroup collection precedes ordinary
unmount and lease closure; a missing VM directory cannot bypass those checks.
Volume-backed VMs refuse unimplemented coordinated memory/rootfs capture.

[Windows local checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-mount-windows-final.json) pass
448 Rust / 43 SDK tests, workspace formatting and strict all-target Clippy.
The original TLS case remains explicitly omitted locally after its earlier
six-minute timeout; complete unchanged Windows/Linux CI is mandatory before main.
[Linux full workspace checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-mount-linux-final.json)
pass all 671 Rust tests, formatting and strict all-target Clippy on the same
508 product inputs. The exact owned final check image is
[positively collected](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-mount-final-check-image-collection.json).
Earlier focused Linux checks pass 35 component cases and their exact owned
[image is also collected](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-mount-lifecycle-check-image-collection.json).
The [13-group actual fixture](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-mount-fixture-preflight.json)
passes static checks only and has not been dispatched. Actual named mounts,
KVM/guest data access and recovery remain unverified. Public volumes, coordinated
volume snapshots/restores, combined M4 and M5-M6 remain required by the unchanged
roadmap. No new runtime capability is published.

The opaque detached preparation source now passes original
[actual gate 46277965282](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-alias-46277965282-archive.json):
all 12 groups on 483 Git-exact inputs, actual read-only/nosuid/nodev/noexec file
mount protection, original holder SIGKILL and positive lease recovery, plus seven
product-collected native backings and complete formatter/host/fixture/image
collection. [Component acceptance](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-alias-actual-acceptance.json)
joins those observations with full CI 46277218850 (1,133 Rust / 86 SDK tests,
503 product inputs). This accepts opaque detached preparation only. Named VMM
aliases, data drives, guest mounts and workload writes, independent volume
snapshots/restores, public volumes, combined M4 and M5-M6 remain required.
Earlier pending preparation statuses below are historical and superseded only
for this private component; the local TLS timeout remains failure evidence.

The detached preparation source c4b918b passes original
[full CI 46277218850](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-alias-ci-46277218850.json): 1,133 Rust / 86 SDK tests,
Windows/Linux workspace format, strict all-target Clippy and static guest ABI/
musl checks on 503 Git-exact product inputs. The unchanged CI includes the original
TLS case; the local timeout and explicitly scoped follow-up remain preserved.
[Software acceptance](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-alias-software-acceptance.json)
accepts only opaque detached file-mount preparation and original lease guards.
The separate 12-group actual gate remains unverified. Named aliases, VMM drives,
guest mounts, independent volume snapshots/restores, public volumes, combined M4
and M5-M6 remain required.

The next [private detached mount preparation](native-mount-preparation.md) holds
the original attachment mutex and prepares an opaque protected kernel object
without publishing a filesystem name, VMM path or descriptor. The
[frozen software checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-alias-local-validation.json)
pass 443 Windows Rust / 43 SDK tests and 376 GNU component cases on 503 matching
product inputs, including all 18 native cases, workspace formatting and strict
all-target Clippy. Both exact owned check images are positively collected.
The original Windows full run is preserved as a TLS timeout failure: the one
existing TLS case remained blocked for over six minutes despite its async
deadline. All other Windows cases pass with that exact case explicitly excluded;
the full unchanged Windows/Linux CI remains required before main integration.
The related upstream platform-verifier report is a candidate explanation, not
confirmed local causation. Production credential verification is unchanged.
The earlier failed compile diagnostic remains preserved. The separate 12-group
actual gate must establish kernel read-only enforcement and original holder
SIGKILL recovery; missing privilege/support in unit tests proves refusal only.
Full source CI and actual preparation acceptance remain pending. Named aliases,
VMM data drives, guest mounts, volume snapshots/restores, public volume support,
combined M4 and M5-M6 remain required.

The private native backing source now passes its original
[actual runsc gate46272720630](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-46272720630-archive.json):
all10 groups, seven original native volumes positively collected through the
product, original formatter/provider/host collection, private fixture absence
and the image/collection receipt. The raw result binds482 Git-exact inputs;
the original [CI46271846062](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-ci-46271846062.json)
passes1,131 Rust/86 SDK checks on502 matching product inputs.
[Component acceptance](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-actual-acceptance.json) accepts
protected native files, logical quota and persistent undispatched leases plus
the runsc formatter. This is not named VMM alias, KVM drive/mount, guest workload
write, volume snapshot/restore, public volume capability or combined M4-M6
acceptance. Those requirements remain open; older pending statuses below are
historical and superseded only for this private component.

The private native backing source98b7665 passes original
[CI46271846062](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-ci-46271846062.json):1131 Rust/86 SDK
checks, workspace format, strict all-target lint and static guest ABI/musl checks
on502 Git-exact product inputs. [Software acceptance](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-software-acceptance.json)
binds the16 local native root cases and exact ten-group actual fixture. This
accepts private backing/undispatched lease software only. Actual native provider
integration remains unverified and must use its own original run. Public volume
capabilities, VMM aliases, drives/mounts, independent volume snapshots/restores,
combined M4 and full M5-M6 remain outstanding.

The final [native software snapshot](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-final-validation.json)
adds complete original-volume admission checks and permanent-history bounds to
closure-before-creation, while retaining closure for existing requests at the
bound. All16 native cases now pass, including the two new pre-effect identity
and history cases. Frozen checks pass444 Windows Rust/43 SDK and374 GNU cases
on502 matching product inputs, workspace format and strict all-target lint. The
second exact [check image is collected](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-check-frozen-image-collection.json).
The earlier14-case passing snapshot and original failed diagnostics remain
preserved. The final source still requires its original CI and separate ten-group
actual provider gate. No public volume, guest drive/mount, volume snapshot or
combined M4-M6 acceptance is inferred from these software results.

The [private native volume backing store](native-volumes.md) implements protected
persistent inode/receipt ownership, original request/count/byte reservations,
single formatter dispatch and collected-parent publication, mutable-data lineage,
monotonic collection and undispatched writer/shared-reader/target-name leases.
Permanent headers retain uncertain quota and spent identities. Current format1
cannot dispatch a VMM alias or claim a guest mount; public capabilities remain
unchanged. Public worker integration, drives/mounts, independent volume snapshots
and restores, combined M4 and full M5-M6 remain outstanding.

[Local validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-local-validation.json) passes444
Windows Rust/43 SDK and372 GNU component cases on502 matching product inputs,
workspace format/strict all-target lint and unchanged public/SQL schemas. All14
new native root cases pass, including incomplete ownership publication, mutable
original data, exact-inode collection, replacement preservation, uncertain quota,
permanent closure and lease exclusion. Existing metadata original-SIGKILL tests
and a new filtered live-writer recovery case also pass. Ready unit formatter
observations are synthetic. The earlier compiler/lint failures and the Linux
[unlink fixture diagnostic](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-unlink-upstream-diagnostic.json)
remain preserved; the product collector guard is unchanged. The exact local
[check image is absent](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-check-image-collection.json),
with useful caches retained and earlier denied directory deletions not retried.

The [ten-group native actual contract](../tests/native_volume_contract.py) and
[separate runsc workflow](../.github/workflows/native-volumes.yml) are prepared.
[Preflight](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-volume-fixture-preflight.json) establishes Python
and embedded-workflow syntax plus CLI wiring only. Actual native formatter/file/
quota/lease integration and source CI remain unverified until their original
runs complete. No KVM volume, guest workload write or volume snapshot is inferred.

The trusted formatter parent now passes its corrected original
[runsc run 46265533646](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-volume-format-parent-46265533646-archive.json):
all eight actual groups, positive original provider/process/cgroup and private
fixture collection, plus the auxiliary image/collection receipt. The same source
b2789df passes [CI 46265510087](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-volume-format-parent-ci-46265510087.json)
with 1,114 Rust / 86 SDK checks on 496 Git-exact product inputs; the actual run
separately binds 476 inputs including its exact workflow and fault fixture.
[Component acceptance](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-volume-format-parent-actual-acceptance.json)
accepts this private trusted-parent prerequisite. The earlier failed run and its
ownership diagnostic remain unchanged. No public volume capability is enabled;
native backings/leases/drives/mounts, independent volume snapshots/restores, public
interfaces, combined M4 and full M5-M6 remain outstanding. Older pending status
below records the historical sequence and is superseded by this acceptance.

The original [runsc run 46264099955](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-volume-format-parent-46264099955-archive.json)
passes all eight formatter-parent groups on 476 Git-exact runtime inputs, with
the contract's original containers/volumes, host processes/cgroups and private
fixture directory positively collected. The overall run remains failed: its
last auxiliary receipt write received PermissionError because the preceding sudo
contract had created the evidence directory as root. The always-step reached
that write after its resource/image absence assertions; no collection receipt
was published. The [diagnostic](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-volume-format-parent-46264099955-cleanup-diagnostic.json)
preserves that distinction and the upstream runner ownership comparison.

The corrected workflow creates the evidence output directory as the runner
before invoking the root-only contract. All Rust product inputs and the complete
actual contract remain unchanged. Runtime guards and private fixture permissions
are unchanged. A corrected original run is required before component acceptance;
native volumes, combined M4 and M5-M6 remain outstanding.

The trusted-parent source d65d77f now passes
[CI 46263319562](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-volume-format-parent-ci-46263319562.json): 1,114 Rust /
86 SDK checks, workspace format, strict all-target lint and static guest ABI/musl
checks on 496 Git-exact product inputs. Its
[software acceptance](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-volume-format-parent-software-acceptance.json)
also binds the final runtime fixture files and final CI trigger. The earlier
static snapshot precedes the trigger-only refinement and remains preserved.
This accepts private parent software only. The eight-group actual runsc gate is
still required; native volume support, combined M4 and full M5-M6 remain open.

The [trusted volume formatter parent](volume-format-parent.md) now supplies the
private Rust daemon/host path: complete original managed-volume/image/tool
bindings, fixed seeding, immutable placement and physical host authorization,
single-dispatch journal phases, independent original-file readback/sealing and
non-deserializable handoff after positive original collection. A new operation
refuses an existing namespace; only recovery of a spent original create may adopt
a positive matching late object. Recovery never reauthorizes tools or reformats.
The caller still owns its permanent backing lease, file and durable journal.

[Final local checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-volume-format-parent-local-validation.json)
pass 444 Windows Rust / 43 SDK and 351 GNU component cases on 496 matching product
inputs, including strict workspace all-target lint, format and public schema
equality. The 25 included image-orchestration cases contain seven new boundaries.
The original compile errors and earlier source snapshots are preserved. All three
owned local check images are positively absent; useful caches remain and the six
earlier denied directory deletions are not retried. Actual provider behavior is
not established by these software cases.

The dedicated actual runsc contract now covers eight planned groups using real
daemon responses, original parent SIGKILL and physical collection. Its runtime
results and full source CI remain pending. No public volume capability is
enabled; native backings, guest drives/mounts, independent volume snapshots and
restore, public interfaces, combined M4 and full M5-M6 remain required. The
existing rootfs expected placement is preserved by the extracted shared checker.
Docs/readme-only pushes skip redundant CI; pull-request checks are unchanged.

The private managed-volume metadata and isolated formatter at 4c3389b pass
[Windows/Ubuntu CI 46259334400](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-volume-format-ci-46259334400.json):
1,107 Rust / 86 SDK checks, strict all-target lint, workspace format and static
guest ABI/musl checks on 489 Git-exact product inputs. The
[private acceptance](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-volume-format-private-acceptance.json) combines
that software result with the nine actual development-runc formatter groups and
positive original-resource collection. [Main alignment](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-volume-format-main-alignment.json)
verifies both original private product snapshots and the accepted public startup
fixture after rebasing the unpublished formatter branch onto bb56534; the older
published volume branch is retained unchanged.

Only this private prerequisite is accepted. gVisor formatter and KVM volume
acceptance remain unverified; native backing/guest mounts, independent volume
snapshot/restore, public volume interfaces, combined M4 and full M5-M6 remain
required. No public volume capability is enabled.

The isolated [volume formatter](volume-format.md) adds Rust inventory/request/
manifest types and `format-volume` / `await-format-volume` to the existing trusted
builder. Full original UUID/request/tool bindings,4 MiB..16 GiB aligned bounds,
fixed workload UID/GID1000/0700, independent fsck/root metadata/whole-file readback,
no-clobber manifest publication and scoped cancellation/collection are implemented.
No caller filesystem path/debugfs command, host mount or workload-disk repair is
accepted. Its private host permit is not self-attested host enforcement; original
parent placement/image/namespace/cgroup observations remain required.

[Reusable actual conformance](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-volume-format-reusable-actual-runc.json)
passes nine runc-development groups, including4 MiB/64 MiB data disks, preserved
original-generation content/inode, authorization/inventory/bounds/isolation
refusals and TERM after an owned4 GiB disk is observed. Test ownership is fresh
and separate from the supplied image owner; all original containers/volumes are
positively absent. The same control logic also passes its earlier fixed-owner
run. The reusable fixture requires explicit development opt-in, immutable image
and new evidence; its three pre-effect refusals preserve existing evidence.

[Frozen software checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-volume-format-local-validation.json) pass444
Windows Rust/43 SDK and326 GNU cases on489 matching product inputs, workspace
format/strict all-target lint and schema equality. Eighteen formatter/library
cases are included in the GNU total. Strict musl formatter lint and all four
static guest release builds pass. The [pinned upstream diagnostic](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-volume-format-root-upstream-review.json)
confirms e2fsprogs1.47.0's0755 root default despite root_owner1000:1000; a fixed
new-file inode2 mode update reaches0700 and independent fsck passes. The original
compile missing-import and actual root-mode refusal remain failed records. Their
resources, both completed actual/check images and diagnostic container are
positively collected. Source, useful Cargo/vendor/BuildKit caches and validation
evidence remain. No denied directory deletion is retried.

This is a private formatter prerequisite. Native volume backing/provisioning,
guest drive/mount, volume snapshots/independent restore, public API/SDK/CLI,
gVisor/KVM volume acceptance, combined M4 and full M5-M6 remain required. No public
volume capability is advertised. Public native startup has separate accepted
main evidence at a2ce7f7; these formatter results do not broaden that scope.

The private volume source f4d14dd now passes
[CI46253024844](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-managed-volume-ci-46253024844.json):1101 Rust/86 SDK
checks across Windows/Ubuntu, with all487 product inputs verified against the
immutable Git objects. [Private component acceptance](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-managed-volume-private-acceptance.json)
combines those results with the matching local suites and exact image collection.
It accepts intent/lease metadata behavior on its independent candidate branch;
native volumes, public volume support and combined M4-M6 remain unaccepted.
The pinned Firecracker source comparison also records that guest block image
identity is derived from backing metadata and bounded independently of API
drive_id. Future guest attachment must validate actual device identity and reject
collisions, including aliases of the root disk.

The independent managed-volume increment adds private Rust intent and SQLite
lease accounting, documented in [managed volumes](managed-volumes.md). Original
installation/volume/generation/creation IDs, bounded capacity and versioned hashes
are immutable. Atomic reservations keep exact retry identity after quota changes
or collection. Unknown dispatched effects retain quota; creation/attachment
dispatch is never reissued from stored metadata. Multiple readers exclude a
writer, and one writer excludes every other open lease. Duplicate backing aliases
and occupied target mount names reject before dispatch. Deletion fences new work,
closes undispatched intents and waits for fresh closure of dispatched attachments
before original backing collection can release quota. Late ACKs cannot reopen
admission. Native provider observations cannot be deserialized from saved rows.

Forward schema27 preserves the published older migrations and no-volume public
wire formats. Reads validate scalar/request/hash/receipt bindings. Permanent SQL
guards retain original identities, spent dispatches, references and closure
receipts. Recovery listings retain original pending/unknown/deleting IDs without
granting another effect permit. The [upstream comparison](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-managed-volume-upstream-review.json)
uses OpenSandbox's typed mount model and keeps independent mounted-volume
snapshot ownership separate from Docker commit and Firecracker memory snapshots.

[Frozen software validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-managed-volume-local-validation.json)
passes441 full-workspace Windows Rust/43 SDK and308 GNU component/native cases
on487 matching product inputs, format, strict workspace/all-target lint and
generated schema equality. Eleven new cases cover bounds, original observation
identity, concurrent quotas/writers, exact retries, unknown/late ACKs, deletion,
SQL guards/corruption, unstarted targets, recovery and26-to27 migration. All19
older-schema reconstruction fixtures remove the new tables before replaying
their original migrations. The initial diagnostic's temporary-borrow compilation
error is preserved; its fixture uses a named specification, then the ten-case
focused check and final full suites pass. The exact owned check image is
positively collected with no owned containers/volumes. This accepts private
metadata/software behavior only. Real backing provisioning, guest mounts, volume
snapshot/restore, public API/SDK/CLI, actual volume acceptance, combined M4 and all
M5-M6 remain required. No volume capability is advertised.

Public native startup is [accepted on main at a2ce7f7](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-public-native-acceptance.json).
[CI46254083593](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-public-native-candidate-ci-46254083593.json)
passes1079 Rust/86 SDK checks on481 Git-exact product inputs.
[Actual KVM46254150962](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-public-native-46254150962-archive.json)
passes all19 groups, including13 public groups, with510 immutable source checks.
The guarded fast-forward integrates exactly that tested candidate chain before
this metadata-only acceptance note. Qualified profiles advertise TemplateStartup
only after current protected independent-task/full-boot probes and their positive
collection; unobserved/legacy/failed/crossed contexts still refuse.

Actual evidence covers finite success, nonzero/timeout/cancel, paused absolute
expiry with dead worker/manager, same-UID ordinary work and scoped setsid cleanup,
target grants/CLI/SSE, actual Start before durable ACK followed by worker SIGKILL
without replay, independent residents after image/source/content/all-pin GC,
full-capacity manager/worker recovery, and captured startup RAM under a fresh
public execution with original agent lineage/start time/nonce. Continued recovery
retains the same VMM/task and one side effect; subsequent exit17 preserves its
terminal result and physically collects the VM before checkpoint GC. All16 VM
generations, eight target references, six pins, two rootfs disks and two
checkpoints have positive collection. All four earlier failed actual reports
remain unchanged. The earlier GNU open cause remains unconfirmed.

Current startup documentation and README status now describe that accepted
contract, including SnapshotRestored.executions and deployment probe requirements.
This accepts the public startup component only. Volume backing/attachment/snapshot/
independent restore, combined M4 and the full M5-M6 scope remain required. Six
historical policy-denied local fixture directories remain retained without retry.
Earlier entries below are source-bound implementation/validation checkpoints.

At19bf659, [CI46252765085](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-public-native-candidate-ci-46252765085.json)
passes1079 Rust/86 SDK checks on481 Git-exact inputs. Its
[original KVM46252801050](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-public-native-46252801050-archive.json)
passes15 of19 total/nine public groups. Actual worker SIGKILL before startup ACK
recovers the original task/start time with one side effect. Ordinary work,
scoped cancellation/auth/CLI/SSE, independent residents after all source/pin/content
GC and full-capacity manager/worker SIGKILL recovery also pass. Complete collection
positively observes absence of all15 original native generations.

The next continuation assertion reads `startup` from SnapshotRestored, whose
actual public contract instead carries `executions` with source-to-fresh-execution
mappings. The [fixture correction](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-restoration-projection-diagnosis.json)
selects the original source mapping and preserves strict target/execution,
Running/start-time, recovery and terminal-failure checks. Fresh GET responses are
retained before assertions. A read-only six-case regression uses the original
actual admission response and rejects foreign source/target/execution IDs,
duplicate mappings and the wrong allocation-response shape. It proves projection
only, not a new runtime observation. All481 product inputs remain unchanged;
the existing430 Windows Rust/43 SDK and297 GNU checks apply. Refreshed nine-file
preflight passes for the same19-group actual gate. Final public continuation,
recovery/failure and complete public startup acceptance remain required. Main
stays235cae9 with startup disabled; volumes/combined M4/M5-M6 remain outstanding.

The native-admission source5a3e511 passes
[CI46250959130](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-public-native-candidate-ci-46250959130.json):
1079 Rust/86 SDK checks on481 Git-exact inputs. Its
[original KVM46250989420](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-public-native-46250989420-archive.json)
passes11 of19 total groups, including five public groups for finite exit0,
nonzero/timeout failure, cancellation and paused absolute expiry. All13 native
generations are physically absent after Complete collection. The gate then
fails its raw execution sandbox-identity assertion during the unacknowledged
Start cut, before that recovery case can be accepted.

The [fixture diagnosis](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-guest-identity-diagnosis.json)
identifies the protocol mismatch: the guest execution has a nil sandbox UUID;
host Worker::normalize supplies the admitted public target identity. The original
assertion omitted its raw reply, so that missing value is not presented as a
recorded observation. The corrected fixture requires the exact task UUID, nil
raw guest identity, authenticated original runtime handle and SQLite target,
then original public execution/target/start time after actual worker SIGKILL.
Raw replies are retained before assertions. All481 validated product inputs
remain byte-identical, so the existing430 Windows Rust/43 SDK and297 GNU checks
remain applicable. The refreshed nine-file preflight passes for the same19
groups. No Rust runtime or public contract changes in this correction. Public
startup acceptance remains pending; main235cae9 stays disabled. Volumes, combined
M4 and M5-M6 remain required.

The corrected Artifacts candidate a1e897f passes
[CI46248397690](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-public-native-candidate-ci-46248397690.json):
1078 Rust/86 SDK checks on481 Git-exact product inputs. Its
[original public KVM46248478303](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-public-native-46248478303-archive.json)
passes configured probes, independent prepared capture, template publication and
API allocation admission, then fails before the target VMM is reserved. Native
creation's supported-feature allowlist omitted the observed TemplateStartup bit.
All six native generations and the probe's one target reference are positively
collected. Neither this failure nor the passing CI accepts public startup.

The [native admission correction](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-native-admission-diagnosis.json)
uses the current observed profile for TemplateStartup, as for native disk/memory
support. A regression calls the actual create entrypoint: unobserved startup and
unrelated PTY reject, observed startup reaches the unchanged hard resource guard,
and zero native VM records remain. Failed allocation gates now capture private
read-only restoration/sandbox diagnostics before cleanup changes desired state.
[Current frozen software checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-public-native-ready-validation.json)
pass430 Windows Rust/43 SDK and297 GNU cases on481 matching product inputs,
format, strict workspace/all-target lint and generated schema equality. The five
focused native metadata cases are included in the GNU total. Both owned images
are positively collected, and the refreshed nine-file preflight passes for the
same19-group actual gate. Both original public failures remain unchanged; the
corrected actual run is required. Main235cae9 keeps startup disabled. Volumes,
combined M4 and all M5-M6 remain outstanding.

The first public-startup candidate277fcf8 passes
[CI46245669041](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-public-native-candidate-ci-46245669041.json):
1076 Rust/86 SDK checks on481 inputs. Its
[original KVM46245726555](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-public-native-46245726555-archive.json)
fails the first template publication before pin dispatch: the public profile
includes probed host Artifacts, while template preflight used the raw backend
profile. Both actual private probes pass; all six native generations and the
original content/references/provider objects are positively collected. This
failure does not accept public startup.

The [capability-composition correction](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-public-native-artifacts-diagnosis.json)
uses the worker's probed storage registration together with current native
Files/Available support in publication and new allocation. All other backend
capabilities remain live checks. Missing storage refuses new effects; accepted
retries keep the original target/execution. The new regression uses separate
synthetic host/backend profiles and covers storage loss without replay.
[Corrected software checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-public-native-ready-validation.json)
pass430 Windows Rust/43 SDK and296 GNU component/native cases with481 matching
inputs, format, strict workspace/all-target lint and schema equality. An initial
GNU fresh-Store::open failure occurred before its test body; the same-source
16-case diagnostic and full GNU recheck pass without changing production SQLite
settings. Its [underlying cause remains unconfirmed](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-public-native-artifacts-init-review.json).
Both fresh check images are positively collected. The current nine-file gate
preflight is unchanged; corrected actual public acceptance remains pending.
Main235cae9 retains startup disabled, with volumes/combined M4/M5-M6 outstanding.

The isolated `codex/m4-template-startup-public-native-gate-20261129` candidate
adds guarded native TemplateStartup advertisement. It requires the current
protected rootfs-probe context, format2, checked independent tasks, exact full
configured boot digest, and confirmed original VM/content collection. Legacy,
failed, crossed or uncollected proofs cannot enable it. Main remains at235cae9
with startup disabled until the candidate's actual public acceptance passes.

The new separate [public startup/RAM gate](../tests/firecracker_template_startup_contract.py)
requires19 actual groups, including ordinary same-UID work and setsid-scoped
cancellation beside a resident, finite/nonzero/timeout/cancel/paused expiry,
durable unacknowledged original Start recovery, exact SDK/CLI/SSE identity,
two-resident full-capacity SIGKILL recovery after image/source/content GC and
captured startup continuation/recovery/failure under a fresh public UUID.
It requires all original generations, six version pins, eight rootfs target
references, memory/disk backings and provider objects to be positively collected.
The [SQLite design reference](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-public-native-upstream-review.json)
informs fault injection through a real writer-lock transaction without changing
product rows; actual runtime observations remain mandatory.

[Candidate software checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-public-native-ready-validation.json)
pass429 Windows Rust/43 SDK and295 GNU component/native tests on481 exact
product inputs, full workspace format/strict all-target lint and schema equality.
The current nine-file preflight verifies only gate syntax/imports/SDK/CLI and
workflow wiring. Additional test-only assertions preserve those product bytes.
Its one owned check image is [positively collected](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-public-native-image-collection.json).
Actual public startup acceptance, volumes, combined M4 and M5-M6 remain pending;
six earlier policy-refused directories remain retained without retry.

[Private captured task evidence is accepted](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-native-acceptance.json).
[Original KVM46242764177](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-native-rootfs-46242764177-archive.json)
passes15 groups at e9e89bf with503 Git-exact inputs: configured independent-task
probe, three actual format2 captures and three prepared cold boots retain the
observed rooted cgroup2/four-command mode and their exact protected boot
configuration. Manager/worker SIGKILL at four-VM capacity, image/content GC and
recapture retain original authority. All eight generations, four disks, four
target references and provider/workflow objects are positively collected.
[Corrected original CI46243720608](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-native-fixture-main-ci-46243720608.json)
passes1075 Rust/86 SDK checks at a7ddac5 with481 verified product inputs. Its only
Rust difference from the KVM source is the cfg(test) canonical fixture path;
release host/guest and hardware-gate source bytes are identical. Both original
runs were archived without redispatch. Public TemplateStartup remains disabled
pending the full public startup/memory gate; volumes, combined M4 and M5-M6
remain required. Six historical policy-refused directories remain retained.

The original native-evidence [main CI46242541920](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-native-main-ci-46242541920-failure.json)
failed on Ubuntu: the metadata regression opened the known `/usr/bin/true`
fixture through the production no-symlink reader and received ELOOP. The
test-only fixture now resolves this known tool's canonical path before opening
it; production trust checks and O_NOFOLLOW remain unchanged. The failed raw log
and cancelled Windows job remain recorded as their original outcomes.
[Corrected software checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-native-fixture-local-validation.json)
pass429 Windows Rust/43 SDK and294 GNU component/native tests, workspace format,
strict all-target lint and schema equality on481 matching product inputs.
The four static guest builds and24 musl tests remain the e9e89bf baseline;
this correction changes only cfg(test) Rust. Its one owned check image is
[collected](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-native-fixture-image-collection.json),
with no owned containers/volumes. Six earlier policy-refused directories remain
retained without retry. Original source-e9e89bf KVM46242764177 continues without
redispatch; actual acceptance and public TemplateStartup remain unverified.

[Capture-bound task ownership](template-startup.md) is implemented as private
startup evidence. PID1 obtains the actual original agent mode before freezing;
forward barrier format2 retains it in the hashed manifest, while old format1
omits it without changing prior hashes. Fresh pin publication/admission binds
that evidence to the full original request and protected boot contract,
including prepared configuration. Missing, serial, crossed or inspected-only
evidence cannot grant startup authority. Exact accepted retries preserve IDs.

The native rootfs probe now reserves resident/cancel/ordinary execution IDs
before effects, then tests independent cold-boot tasks and positive scoped
cancellation. The child emits readiness after setsid. Its bounded result is
separate from basic rootfs support; original VM collection remains required.
This private increment still does not advertise TemplateStartup.

[Native candidate e9e89bf software validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-native-local-validation.json)
passes429 Windows Rust/43 SDK,294 GNU component/native tests and24 musl agent/init
tests plus four static guest builds. All481 product inputs match. The current
five-file actual-gate preflight supplements the original frozen reports after
adding test-only mode reads in three prepared cold boots; no product source
changed. Actual capture/prepared evidence awaits its source-bound KVM run.
The full public startup gate, volumes, combined M4 and full M5-M6 remain required.
All four owned diagnostic/check images are collected; six earlier refused
crash directories remain retained without retry.

Public status sourcea69f336 [main CI](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-public-main-ci-46238586548.json)
passes1065 Rust/86 SDK tests with480 verified inputs. It was archived from the
original run without redispatch.

[Public original startup status](template-startup.md) is implemented on
allocation, execution, cancellation, SSE and retained-restoration views.
Target-scoped credentials retain their existing read/execute boundaries;
private diagnostic reasons are projected without changing stored observations
or command output. Rust/Python clients bind startup to its original target and
validate launch/terminal evidence. CLI waiting preserves its original execution
UUID and refuses an Unknown startup despite a succeeded historical operation.
Content-only wire responses still omit the optional field. Domain schemas now
export all public catalog/allocation types.

[Windows public-contract checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-public-windows-corrected.json)
pass426 full-workspace Rust/43 SDK tests, format, strict all-target lint and
generated schema equality with480 frozen inputs. [GNU corrected checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-public-linux-corrected.json)
pass271 component tests plus workspace/all-target lint, format and generated
schema equality on the same480 inputs. The initial GNU503, original passing Windows report and bounded
[synthetic-heartbeat correction](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-public-restoration-heartbeat-diagnosis.json)
are retained; the original status-only assertion did not confirm the503 cause.
Live TemplateStartup is still unavailable until exact-content native probes
and actual startup KVM acceptance. Volumes, combined M4 and full M5-M6 remain
required.

The public increment's [check image is positively collected](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-public-image-collection.json);
owned containers/volumes are absent and useful caches remain. The six previously
refused crash directories remain retained without retry.

The prior private dispatch source5686fd8 [main CI](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-dispatch-main-ci-46236820963.json)
passes1061 Rust/86 SDK tests on477 byte-verified inputs, observed and archived
without redispatch.

[Private startup dispatch and captured memory continuation](template-startup.md)
are implemented with forward schema26. Dispatch is durable before RPC; lost
replies inspect the same execution and a spent missing execution is never
restarted. Activation waits for persisted original Running or finite
Succeeded/exit0/Complete status. Failed/cancelled/timed-out startup collects its
original target and retries unconfirmed collection. Memory continuation preserves
original agent/start/cursor authority under a v2 hash and never reruns a retained
or already completed startup. Explicit TaskOwnership refuses serial/old guests.

[Current frozen software checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-dispatch-local-validation.json)
pass424 Windows Rust/43 SDK,245 GNU component and23 musl agent/init tests plus
four static guest builds on477 inputs. Strict workspace/all-target lint passes.
Default-stack worker tests cover lost replies, ordinary-command coexistence,
finite startup, cancellation/timeout, paused expiry, memory continuation and
collection retry. The [Tokio-backed stack correction](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-dispatch-upstream-review.json)
retains original failures; extra frame diagnostics are counted separately.
Both owned check images are collected. Six archived crash fixture directories
remain after automatic approval refused collection; exact paths/no-retry rules
are retained in the two refusal receipts. Public startup remains unavailable
pending exact-content native probes and actual
KVM acceptance. Volumes, combined M4 and full M5-M6 remain required.

The prior schema25 source58c9ae3 [main CI](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-bindings-main-ci-46232340189.json)
passes1031 Rust/86 SDK checks with470 byte-verified inputs. This original run was
observed and archived without redispatch. Previous component results follow.

[Actual guest task ownership is accepted atb979254](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-agent-tasks-native-acceptance.json).
[Original KVM run46230814025](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-agent-tasks-native-46230814025-reverified-archive.json)
passes18 groups with476 Git-exact inputs and Complete collection of eight
execution receipts and six native generations. Three original same-UID tasks,
scoped setsid cancellation/timeout, shared0600 access, protected membership and
CLOEXEC, pause and worker/manager SIGKILL retain exact guest/process/group
identities. [Main CI1023 Rust/86 SDK](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-agent-tasks-musl-ci-46230778982.json)
passes467 matching inputs. The first musl build failure and the independent
archive's mistaken32-vs40 probe ceiling remain retained; the same original raw
artifact passes a source-derived offline revalidation without rerunning KVM.
The completed task checkout is [collected](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-agent-tasks-worktree-collection.json)
with4120 tracked files preserved in main ancestry and all owner resources absent.

[Private startup execution binding](template-startup.md) now uses schema25 to
admit the original target and a fresh immutable command execution atomically.
Exact retries retain both IDs; current capability rejection rolls back all
reservations. SQL and read-side checks retain the original command, and activation
refuses missing/unacknowledged/foreign execution state. [Matching software checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-bindings-local-validation.json)
pass409 Windows Rust/43 SDK and142 GNU store/core/protocol tests with format and
strict workspace/all-target lint on470 inputs, including four new SQLite cases.
The initial migration fixture failures and17 historical downgrade corrections
are [retained](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-bindings-migration-diagnosis.json).
The owned GNU image is [collected](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-startup-bindings-image-collection.json).
Startup worker scheduling, recovery, failure/TTL/cancel and memory continuation,
public startup status/clients and actual startup acceptance still need completion.
No live profile advertises startup. Volumes, combined M4 and all M5-M6 remain required.

[Actual public template allocation is accepted at652a0de](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-allocation-native-acceptance.json):
[run46226607177](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-allocation-native-46226607177-archive.json)
passes all19 actual groups, with491 Git-exact hardware inputs including466
frozen software inputs. [Main CI1013 Rust/86 SDK](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-allocation-admission-main-ci-46226501343.json)
passes at the same source. Explicit old/current versions create two independent
targets with frozen pids64/80. A stopped original VMM keeps the live worker's
retirement blocked before copy acknowledgement; worker SIGKILL loses that
original reply and recovers the same target/operation/receipt. Both targets
survive all five pins closing and source/image/content GC, then full-capacity
manager/worker SIGKILL with original VMM/supervisor ownership and scoped UID1000
commands. Exact Python and actual Rust CLI retries keep their original targets.
Positive collection covers seven generations, three target references, three
content disks, five pins, both public targets and all provider/fixture objects.

The [original run46223960325](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-allocation-native-46223960325-archive.json)
is retained as Failed with Complete physical collection and zero admitted
targets. Its parallel admissions assumed simultaneous native verification;
the backend has one verifier and nonblocking reservations. Ordered admission
now passes the same19 groups. The exact original private error remains
unconfirmed because that fixture did not retain host service diagnostics.
Bounded host-only exchange/stage events now preserve failure details while
public projections remain redacted, following the [upstream review](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-allocation-admission-upstream-review.json).

[Windows405 Rust/43 SDK and GNU205 component checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-allocation-admission-local-validation.json)
pass on466 identical inputs, including public API transport through the actual
authenticated Worker router with synthetic native replies. Per-task startup
ownership/scheduling, volumes, combined M4 and all M5-M6 remain required.

Public [explicit-version allocation](template-allocations.md) is implemented with
separate global TemplateUse grants, original-pin preflight, immutable target
admission, safe target views and REST/Rust/Python/CLI. [Applicable local checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-allocation-api-local-validation.json)
pass 404 Windows Rust/43 SDK and 204 GNU changed-component Rust checks on
the same 466 frozen inputs, including four worker, three HTTP, two Rust SDK,
one actual CLI and three Python contracts. The unchanged privileged native
fault baseline575 remains retained for combined stage acceptance. [Owned image collection](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-allocation-api-image-collection.json)
is complete; initial HTTP/SDK fixture failures are retained and corrected.
Actual targets are accepted at652a0de above. Startup, volumes and complete
M4-M6 remain required. No startup capability is advertised.

Private [immutable template target references](template-allocations.md) now
use one schema 24 transaction for version/defaults/target/operation admission.
Retirement waits before native close and before acknowledgement until every
original target has a validated independent copy or positive collection;
failed/cancelled operations and process death retain usage. [Local checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-allocations-local-validation.json)
pass 394 Windows Rust/40 SDK and 575 GNU Rust checks on the same 458 frozen
inputs, including six SQLite and one worker-reopen contracts. The owned GNU
image is [collected](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-allocations-image-collection.json).
The initial legacy-fixture failure and [fourteen historical fixture corrections](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-allocations-migration-diagnosis.json) remain retained.
Runtime receipts are synthetic: public allocation, actual template targets,
startup, volumes and combined M4-M6 remain required.

Actual public catalog/native management is [accepted at source291d426](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-catalog-native-acceptance.json).
[Corrected KVM run46217757546](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-catalog-native-46217757546-archive.json)
passes all 15 groups, including nine public catalog groups, with 479 Git-exact
hardware inputs and the same 455 runtime inputs as [CI977 Rust/80 SDK](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-catalog-probe-main-ci-46217640264.json).
Native default preflight, public grants/retries/current CAS, original-key
cancellation/retirement and worker/manager SIGKILL recovery after source/image
GC are proven. Five original native pin keys remain permanently closed;
five generations (four original plus one positively collected basic worker
profile probe), one probe target reference and three disks have confirmed
collection. The original failed gate remains retained. This accepts catalog
management only: template allocation/startup, volumes and combined M4-M6
remain required, with no template execution capability advertised.

The [first actual public catalog gate](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-catalog-native-46215771433-archive.json)
failed after six public groups, with positive final physical collection. Its
[source-bound diagnosis](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-catalog-probe-recovery-diagnosis.json)
identifies a fixture assumption: restarting a worker with spare capacity runs
and collects one basic profile-probe VM. Manager recovery is checked separately
before worker startup; the corrected fixture now requires that exact collected
probe, preserves all four original generations and five original pins, and
requires five final generations/one probe target reference/three disks. Its
[preflight](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-catalog-probe-recovery-preflight.json) passes
against the same 455 runtime inputs. The original failure remains retained;
this preflight predates the corrected native acceptance recorded above; full M4-M6 remain unverified.

Public template catalog management is [integrated on main](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-public-main-integration.json)
at source 594ef5d. [Main CI 46215647833](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-public-main-ci-46215647833.json)
passes 977 Rust/80 SDK checks on the same 455 frozen inputs. Its
[completed checkout and owner resources are positively absent](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-public-worktree-collection.json);
all 4032 tracked files remain in immutable main ancestry. Public DTOs,
explicit global template grants, typed operation authorization, bounded pages,
exact retries and REST/Rust/Python/CLI management are implemented. Five HTTP/
SQLite, three Rust SDK, one actual CLI and four Python contracts cover lost
replies, UUID collisions, redaction, legacy keys, pages and confirmed closure.
Windows socket fixture source review and delayed-header verification, initial
failures and corrected checks remain retained. Native IPC was unverified at that software-only checkpoint. Independent
version-to-target references, allocation/startup, actual template instance
acceptance, volumes and combined M4-M6 remain required. No template execution
capability is advertised.

Public [template catalog management](template-management.md) is implemented with
explicit global `templates` grants, typed operation authorization, public-only
DTOs, bounded pages, exact retries, REST/Rust/Python and CLI. Targeted synthetic
checks pass five HTTP/SQLite, three Rust SDK, one actual CLI and four Python
contracts. [Matching frozen local checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-public-local-validation.json)
pass 387 Rust/40 SDK on Windows and 568 Rust on Linux, format and strict
workspace/all-target Clippy on 455 inputs. The owned test image is collected;
corrected initial diagnostics remain retained. Earlier content-only
keys project `legacy_unverified`, never validated Ready; source reservations
still require original permanent closure. Actual catalog-to-native IPC,
independent allocation/startup, template hardware acceptance, volumes and
combined M4-M6 remain required. No template execution capability is advertised.

The [targeted native catalog fixture](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-public-catalog-native-refined-preflight.json)
passes static syntax/import/SDK, CLI dependency/mixing refusal and workflow
wiring checks without allocating resources. It requires nine catalog cases
and six retained guest groups in the separate KVM workflow. Actual execution
and positive collection are still unverified; instance allocation/startup,
volumes and full M4-M6 requirements remain unchanged.

Private template publication reconciliation is [integrated on main](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-worker-main-integration.json)
at source d4eacd9. [Main CI 46211098327](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-worker-main-ci-46211098327.json)
passes 959 Rust/72 SDK checks on the same 444 frozen inputs. Its
[completed checkout and owner resources are positively absent](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-worker-worktree-collection.json);
all 4003 tracked files remain in immutable main ancestry. The worker
reuses original publication/close keys, requires fresh verification and bound
native machine defaults, preserves uncertain source usage and closes losing
or cancelled versions before release. Synthetic worker/native projections
and actual SQLite tests cover reopen, late replies, invalid defaults, legacy
keys and bounded fair scheduling. Actual catalog-to-native IPC, public
DTO/grants/pages/REST/Rust/Python/CLI, independent allocation/startup, actual
template acceptance, volumes and combined M4-M6 remain required. No public
template capability is enabled.

Private [template publication reconciliation](template-publication-reconciliation.md)
is implemented. The worker reuses the original pin for fresh verification,
retains uncertain references, closes cancelled/losing publication keys and
binds native machine defaults before Ready. [Matching local checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-worker-local-validation.json)
pass on 444 frozen inputs: Windows 378 Rust/36 SDK and Linux 559 Rust,
format and strict workspace/all-target Clippy. Eight worker, twelve catalog,
four generic and five native projection contracts include cancellation,
reopen, late replies, invalid defaults and bounded fair scheduling. The
owned local test image is collected. Actual catalog-to-native
IPC, public interfaces, allocations/startup, volumes and combined M4-M6
remain required. No public template capability is enabled.

Private template catalog persistence is [integrated on main](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-catalog-main-integration.json)
at source 14c8517. [Main CI 46207697666](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-catalog-main-ci-46207697666.json)
passes 936 Rust/72 SDK checks on the same 442 frozen inputs. Its
[completed checkout and owner resources are positively absent](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-catalog-worktree-collection.json);
all 3991 tracked files remain in immutable main ancestry. The failed
migration fixture is corrected and collected; original failure evidence and
the Windows returned-error database preservation test are retained. This is
private schema23 persistence and synthetic backend binding evidence. Actual
catalog-to-native behavior, native machine-spec validation, public interfaces/
grants/pages, allocation/startup, the template hardware gate, volumes and full
M4-M6 remain required. No public template capability is enabled.

Private [immutable template catalog persistence](template-catalog-persistence.md)
is implemented and [locally validated](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-catalog-local-validation.json)
on 442 identical frozen inputs: Windows 367 Rust/36 SDK and Linux 547 Rust
tests, format and strict workspace/all-target Clippy. Schema23 reserves source
usage before native dispatch, binds the normalized source/spec and original
pin intent, uses expected-current publication CAS and requires permanent
closure before release. Ten catalog contracts and a returned-error pool
closure test include independent-pool races, reopen, old reply replay,
migration, quota and corruption; all19 store library tests pass. The original
failed migration fixture is corrected and positively collected, with its
failure evidence retained. The owned test image is collected. No public
template API/capability, native orchestration or startup is enabled. Actual
catalog-to-native behavior remains unverified; native machine-spec validation,
public interfaces/grants/pages, independent allocation/startup, actual template
gate, volumes, final M4 and M5-M6 remain required.

The private template pin runtime bridge is [integrated on main](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-bridge-main-integration.json)
at source 56ba6df. [Main CI 46203327797](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-bridge-main-ci-46203327797.json)
passes 914 Rust/72 SDK checks on the same 435 frozen runtime inputs. Its
[completed checkout and owner resources are positively absent](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-bridge-worktree-collection.json);
all 3968 tracked files remain in immutable main ancestry. Original local
HTTP failure and unchanged focused/full retest evidence are retained. The
bridge is validated by synthetic binding tests and compilation, with actual
bridge IPC/catalog-to-native behavior still unverified. No public template
capability is enabled. Catalog transactions, normalized specs, allocations,
startup ownership, public interfaces, volumes, full M4 and M5-M6 remain required.

The [private template content-pin runtime boundary](template-runtime-pins.md)
is implemented and [locally validated](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-bridge-local-validation.json)
on 435 identical frozen inputs: Windows 356 Rust/36 SDK and Linux 536 Rust
checks, format and strict workspace/all-target Clippy. Three generic and four
native projection contracts reject crossed publication/source identities,
unverified Held replies and unconfirmed closure. Ordinary inspection grants
no fresh verification; a closed key cannot publish Ready. The owned local
test image is positively collected. These synthetic contracts do not prove
actual bridge IPC or catalog-to-native publication. The earlier 17-group
native KVM result remains bound to source af95b18. No public template capability
is enabled; catalog transactions, normalized specs, version CAS, source
reservations, allocations, startup ownership and public interfaces remain
required, together with volumes, combined M4 stage and M5-M6.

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

Native template content references are [accepted](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-pins-acceptance-summary.json)
on sourceaf95b18. [CI46198551500](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-pins-ci-46198551500.json)
passes904 Rust/72 SDK checks on431 inputs. [Actual KVM46198609433](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-pins-46198609433-archive.json)
passes17 groups with Complete collection. Two immutable version holds retain
prepared rootfs content after original image/source collection; unrelated content
can be collected. Two48/64-task guests get independent disks and keep their
original VMM/supervisor identities across two manager/worker SIGKILL recoveries
at full capacity. Held references block GC until each closes; original content
GC preserves both independent guests and exact SDK/CLI retry. Closed and never-
dispatched version keys remain permanently spent. All six native generations,
three disks/target references, four logical pins and provider objects are
positively collected. All431 runtime and all actual-gate inputs remain unchanged
through this merge. The native layer binds an opaque normalized-version digest;
public template catalog/spec validation/version publication/allocation remains
required, together with volume snapshots, final combined M4 stage and M5-M6.

Prepared-memory is [integrated and verified on main](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-memory-prepared-main-integration.json).
Mergeef9604c passes [main CI46194495664](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-memory-prepared-main-ci-46194495664.json):897
Rust/72 SDK checks on the same428 inputs. All452 inputs from the17-group actual
prepared-memory gate remain unchanged. The completed candidate [checkout and
its owner resources are positively absent](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-memory-prepared-worktree-collection.json);
3924 tracked files remain in its immutable ancestor source and all three final
untracked evidence files are byte-exact in committed main. Useful Cargo/vendor/
BuildKit caches remain available. Immutable template/content references, separate
volume snapshots, the final combined M4 stage and M5-M6 remain required.

Prepared-image memory continuation is [accepted](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-memory-prepared-acceptance-summary.json)
on sourcedc67118. [CI46192854052](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-memory-prepared-ci-46192854052.json)
passes897 Rust/72 SDK checks on428 inputs. [Actual KVM46192887494](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-memory-prepared-46192887494-archive.json)
passes17 groups with Complete collection: direct and rootfs-derived prepared
sources restore after original image/content GC, keep exact40/64-task resources,
sealed source/boot proofs and the original RAM jobs, and survive manager/worker
SIGKILL at two-VM capacity with unchanged VMM/supervisor/execution start identity
and advancing counters. The original nonces complete or cancel with confirmed
descendant cleanup. Later rootfs recapture boots an independent72-task target.
Cross-image requests allocate nothing; exact retries retain permanent single-use
identity after content GC. All11 native generations, three rootfs disks/references
and three memory backing sets are positively collected. All428 runtime inputs
and all actual-gate inputs remain byte-identical through this merge. The earlier
configured-memory and prepared-rootfs cuts remain separately recorded. Templates,
volume snapshots, the full combined M4 stage and M5-M6 remain incomplete.

Both origin increments are [integrated with main CI](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-origin-main-integration.json).
Prepared-rootfs merge14a98c2 passes [main CI46187177364](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-prepared-main-ci-46187177364.json):888
Rust/72 SDK checks on425 inputs, preserving446 inputs from its15-group actual
gate. Memory-origin merge3932791 passes [main CI46187407932](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-memory-origin-main-ci-46187407932.json):893
Rust/72 SDK checks on426 inputs and preserves433 inputs from its14-group configured
memory gate. These are individual source cuts; the prepared-rootfs hardware gate
was not rerun on the later426-input runtime. Full combined M4 stage regression,
prepared memory continuation, templates, volumes and M5-M6 remain unaccepted.
Both completed origin checkouts and their owner resources are positively absent;
source and all delivery evidence are retained in main/history.

Both completed origin [worktrees are collected](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-origin-worktrees-collection.json).
Their immutable sources remain ancestors of main3932791; all four final delivery
files are byte-exact in committed main. Both checkout directories and Git
registrations are absent, and both owners' local images/containers/volumes are
positively absent. Source, useful caches and validation evidence remain available.
Full M4-M6 remains incomplete.

The memory-origin metadata increment is [accepted](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-memory-origin-main-acceptance-summary.json)
on source0494b7f. [CI46184090758](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-memory-origin-ci-46184090758.json) and
[delivery CI46186038193](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-memory-origin-delivery-ci-46186038193.json)
pass893 Rust/72 SDK checks on the same426 inputs.
[Actual memory46184210901](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-memory-origin-46184210901-archive.json)
passes14 configured-baseline groups with433 verified inputs and Complete
collection. Origin is sealed before effects and bound into the immutable memory
reference and single-use restoration intent; crossed/stripped origins fail.
Known legacy absent-origin references retain their exact serialization/digest.
Actual RAM/execution continuation, positive source absence, same-generation
manager recovery, cancellation and all three backing-object collections pass.
All426 runtime and433 actual-gate inputs remain byte-identical through this
merge. Prepared-memory admission remains disabled; no new capability is exposed.
The prepared-rootfs cut below remains separately recorded. Combined M4 stage
acceptance, prepared memory continuation, templates, volumes and M5-M6 remain open.

Prepared-origin public rootfs is [accepted](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-prepared-acceptance-summary.json)
on sourced79f001 by [CI46185935792](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-prepared-source-recovery-ci-46185935792.json):888
Rust/72 SDK checks with425 verified inputs. [Actual KVM46186056851](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-prepared-46186056851-archive.json)
passes15 groups with446 byte-verified inputs and Complete collection. Original
image jobs/chunks can be collected before capture; two48/64-task independent
targets and a72-task recaptured replacement retain the original prepared identity
and protected guest configuration. Cross-image restoration allocates nothing.
Across manager/worker SIGKILL at four-VM capacity, both original source executions
continue with unchanged IDs/start times and increasing counters; all four VM
generations/processes/supervisors remain unchanged. Independent targets still
execute fresh UID/network/environment probes. Eight native generations, four
target references and four disks are positively collected. Configured public
rootfs acceptance remains valid. Prepared memory continuation, templates, volumes
and full M4-M6 remain incomplete.

The configured public rootfs increment is [accepted](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-public-acceptance-summary.json)
on source7cbc3c0. [Full CI46176375139](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-public-finalization-ci-46176375139.json)
passes885 Rust/72 SDK tests across both jobs with424 byte-verified inputs.
[Actual KVM46176413002](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-public-46176413002-archive.json) passes14
groups with441 byte-verified inputs and Complete native/provider/content/reference/
fixture collection. It verifies the actual optional capability probe, REST,
both Python SDKs and Rust CLI, two independent resource requests, source content
GC, same-generation worker/manager SIGKILL recovery at full VM capacity, and
pre-allocation cancellation with a permanent unused-target closure. Six native
generations are absent and three original target references are positively closed.
The successful-inspector/outer-Ready publication interval remains Pending until
the original store commits Ready. An original persisted source release remains
idempotent after later source VM collection. Prepared-image origin is developed
separately; full M4-M6 remains incomplete.

The accepted source is [promoted to main](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-public-promotion.json)
through e0a138b with all441 actual inputs unchanged. Its separate
[main CI46178226454](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-public-main-ci-46178226454.json) passes both
jobs with885 Rust/72 SDK checks. The
[completed capability checkout is collected](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-capability-worktree-collection.json):
its3835 tracked files remain reachable through the accepted merge parent, and
three final delivery files are byte-exact in committed main. The checkout and
Git registration are absent; its owned images, containers and volumes are absent.
The independent prepared-origin checkout and useful caches remain available.

The M4 native/worker rootfs bridge is [accepted](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-public-bridge-acceptance-summary.json)
on source7beaa708. [Full CI46168892116](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-public-bridge-ci-46168892116.json)
passes both jobs with421 verified inputs and878 Rust/72 SDK aggregate passes,
including static guest ABI/musl checks. [Actual KVM46168965034](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-public-bridge-46168965034-archive.json)
passes37 groups with424 byte-verified inputs and Complete native/provider/content
collection. The gate retains source continuation, isolated inspection, manager
and supervisor death at actual partial target copies, two fresh independent VMs
and physical/reference collection. It adds two source-bound unused capture
closures across actual manager death, unused-target closure, two original copy
observations and the native target collector. All three actual target references
are positively closed. Strict Ready retry equality includes original source
release/collection status.

The accepted bridge is [promoted](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-public-bridge-promotion.json)
to main through aeef80f without a forced update, with421 runtime inputs preserved
byte-for-byte. The [completed bridge worktree is collected](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-public-bridge-worktree-collection.json):
all3819 tracked files are preserved in main (3486 exact bytes,333 UTF-8 line-ending
differences only), its checkout and Git registration are absent, and its owner835
images/containers/volumes are absent. The independent capability checkout, useful
caches and unrelated worktrees remain available.

## Earlier development cuts

The following records retain the validation state at their original cuts.

The corrected public [run46173136002](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-public-46173136002-archive.json)
passes its actual capability probe and admits public capture, then fails during
inspection publication. Unlike the older failed run, this run has positive
Complete native/provider/content/reference/fixture collection. Its original
inspector journal contains a validated successful result and no error. The
[diagnosis and pinned Kubernetes Job comparison](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-public-finalization-diagnosis.json)
identify a read between the inspector's Collected journal write and the enclosing
disk-store Ready commit: public projection incorrectly made that intermediate
state Failed. The correction keeps it Pending, while missing results and errors
still fail; only the original outer Ready commit can authorize restoration.
An additional SQLite regression makes an already persisted original-source
release idempotent after later source GC, retaining original handle/kind/dispatch
checks and protection of any later capture fence. The first new SQLite fixture
was corrected to use the required Stopping transition before Terminated; failed
checks are retained. A later all-pass run changed a source comment during its
frozen interval and is not acceptance. The unchanged
[final Windows check](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-public-finalization-windows-frozen.json)
passes format, strict workspace/all-target clippy,351 Rust and36 SDK tests on424
inputs. The [frozen Linux check](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-public-finalization-linux.json)
passes format, strict workspace/all-target clippy and512 Rust tests on the same424
inputs. Its exact local image is positively
[collected](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-public-finalization-image-collection.json).
Corrected full CI and the14-group actual public gate remain pending. Full M4-M6
remains incomplete.

The first [public rootfs run46170292083](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-public-46170292083-archive.json)
fails after its real capability probe completes. The original probe source and
target are positively collected and its disk is absent, but public capture gets
HTTP422 before admission. The [diagnosis and pinned OpenSandbox comparison](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-public-admission-diagnosis.json)
identify a public handler still restricted to MemoryAndDisk and a restoration
handler always selecting MemorySnapshot. The correction selects RootfsSnapshot
for rootfs capture and from the stored restoration kind, preserves durable exact
retry before current profile checks, and leaves volume operations unsupported.
A new actual HTTP/SQLite rootfs-only profile regression covers capture, two fresh
restoration requests with different resources, global creation authority, lost
private reply, worker retirement, immutable retries and private-field stripping.
It passes locally; its runtime observations remain synthetic.

The failed run also leaves final cleanup Unknown: its post-drain helper called a
cleanly closed manager, while its hard-kill recovery helper intentionally does
not reopen ordinary clean exits. Recorded VM resources and provider containers/
volumes are observed absent, but complete historical content/reference/fixture
collection is not proved. The corrected finalizer explicitly reopens this same
installation only for original-owner GC, then closes it. Raw REST error bodies
and probe journals are now preserved before cleanup. The new actual fixture also
cancels a target before VM allocation at full capacity, kills/restarts the worker,
checks the original unused-ID closure and late-create refusal, and collects its
source content. [Fixture preflight](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-public-admission-fixture-preflight.json)
establishes syntax/help only. The new actual gate will require14 groups.
[Frozen Windows checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-public-admission-windows.json) pass
format, strict workspace/all-target clippy,350 Rust and36 SDK tests.
[Frozen Linux checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-public-admission-linux.json) pass strict
workspace/all-target clippy and510 Rust tests on the same424 unchanged inputs.
The exact local test image is positively [collected](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-public-admission-image-collection.json).
[Corrected full CI46173046552](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-public-admission-ci-46173046552.json)
passes both jobs with882 Rust/72 SDK aggregate passes and424 verified inputs.
Its actual public run is the failed finalization cut above; it establishes no
public acceptance. The earlier CI880 below validates only its earlier source.
Full M4-M6 remains incomplete.

The active candidate implements a durable actual rootfs capability probe. It
requires original source continuation, isolated pinned inspection, independent
cold boot, fresh execution, post-content-GC disk independence and positive
source/target/inspector/content collection. Cache reuse checks the current
provider/image/runtime context and re-observes original resource absence.
Interrupted checks authorize cleanup only, and optional failure keeps basic
native lifecycle available without rootfs support. The initial protected root
Linux run passes format, strict workspace/all-target clippy and509 Rust tests,
including two new probe recovery/identity cases. The shared validation status
correction is now incorporated. [Final Linux checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-capability-linux-status.json)
pass strict workspace/all-target clippy and509 Rust tests; the [Windows check](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-capability-windows-initial.json)
passes format, strict workspace/all-target clippy,349 Rust and36 SDK tests.
Both reports bind the same423 unchanged inputs. Both exact local check images
are positively collected, including [the final image](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-capability-status-image-collection.json).
See [the probe contract](rootfs-public.md).
[Full CI46170152091](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-capability-ci-46170152091.json) passes both
jobs on runtime source9707ae6, with423 byte-verified inputs and880 Rust/72 SDK
aggregate passes, including the static guest ABI/musl checks. The dispatch-only
follow-up93d6881 preserves those423 inputs. Its first actual public run is the
failed historical run diagnosed above; it does not establish public acceptance.

The prerequisite bridge actual run46165685639 is terminal failed after18 groups:
isolated disk inspection and original inspector collection passed, but the
strict Ready retry equality exposed missing source status fields in `validate`.
The shared correction preserves the equality requirement and records retry
payloads. Source2eff8cf remains the base of this independent worktree; at that
cut corrected bridge and public acceptance still required their separate gates.
Corrected bridge source7beaa708 passes full CI46168892116 and actual
KVM46168965034 with37 groups,424 inputs and Complete collection. It is
[accepted and promoted to main](https://github.com/mark0-cn/GoldenHoop/commit/e79f69e6e9b1a7f2a9f1124eac2c0d482bf30f72).
Its completed checkout is positively collected after preserving3819 tracked
files in main. This independent candidate still starts from source2eff8cf;
integration must preserve the accepted bridge evidence and frozen423 inputs.
The new targeted public rootfs workflow submits actual REST, synchronous and
asynchronous Python SDK and Rust client/CLI operations, creates two targets with
different task ceilings, checks fresh execution tables/counters, deletes source
content while targets remain writable, and kills/reconnects worker and manager
at full VM capacity. It collects original native/provider/content/reference
owners after drain. Its [preflight](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-public-fixture-preflight.json)
establishes Python syntax and CLI flag wiring only; actual execution is pending.
Public cancellation/earlier allocation faults remain separate required coverage.
No full M4-M6 acceptance is claimed.

The next M4 increment bridges rootfs native operations and worker reconciliation.
It adds permanent source-bound unused-capture closure, original-operation recovery,
strict Ready/copy projections and native target collection, including the
pre-journal target window. The worker preserves source continuation, separates
failure from cleanup, permits durable deletion during capture, and activates only
the original fresh target after copy acknowledgement and ping. Ten focused
Windows worker tests pass, including actual SQLite reopen, multi-target GC,
late cancellation, lost replies, unsupported/foreign observations and cleanup
uncertainty. The [native closure checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-public-native-linux-closure.json)
and [initial capture projection checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-public-projection-linux-initial.json)
cover earlier source cuts with26 and3 tests respectively; their images are
positively collected. [Frozen Windows checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-public-bridge-windows-initial.json)
pass format, strict workspace/all-target clippy,349 Rust and36 SDK tests.
[Linux bridge checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-public-bridge-linux-initial.json) pass
strict runtime/store/control/native/images all-target clippy and44 focused tests.
Both reports bind the same421 unchanged inputs. The exact check image is
positively [collected](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-public-bridge-image-collection.json).
Full frozen-source CI is pending. Extended actual KVM closure/copy-observation/target-collection cases
are implemented but unverified. No public rootfs capability is advertised: the
configured actual probe and public REST/both SDK/CLI acceptance remain required.
See [the bridge contract](rootfs-public.md). Full M4-M6 scope is unchanged.
The [opaque-handle preflight](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-public-bridge-handle-preflight.json)
records cancellation of run46165181500 during its Rust build, before the actual
VM test step. Owned-image collection passed. The fixture had omitted the existing
BackendUnavailable mapping for an opaque foreign-generation handle; accepting
that uncertainty does not grant collection authority. Original receipt/VM identity
and absence-of-allocation assertions remain required. All421 runtime inputs are
unchanged, so full CI46165135232 remains the frozen-runtime gate. A new actual
run is required for the fixture correction; no hardware acceptance is claimed.

The M4 public-rootfs store foundations now have identity-bound runtime types,
schema22 and separate per-target independent-copy references. Rootfs source
release is distinct from content collection; memory's single restoration claim
and retained-execution foreign keys remain intact. Target resource admission,
late-result cancellation, original reference identity, source GC fencing and
actual SQLite upgrade/reopen are covered by four new store tests and two runtime
binding tests. [Windows checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-public-store-windows-initial.json)
pass format, strict workspace/all-target clippy,339 Rust and36 SDK tests.
[Linux checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-public-store-linux-initial.json) pass format,
strict runtime/store/native/images all-target clippy and98 runtime/store tests.
Both reports bind the same413 source inputs. The exact Linux check image is
positively [collected](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-public-store-image-collection.json).
See the [internal contract and pinned upstream comparisons](rootfs-public.md).
All new backend support defaults to false; no public rootfs capability is
registered by this increment. [Full CI46157959346](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-public-store-ci-46157959346.json)
passes both jobs on frozen source868d27f with413 verified inputs and850 Rust/72
SDK passes across jobs, including the static guest ABI/musl checks. The
[acceptance summary](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-public-store-acceptance-summary.json)
accepts only these internal types and database semantics. Native adapter
projection and durable pre-reservation closure, worker reconciliation, public
REST/both SDK/CLI and actual public backend acceptance remain required, alongside
the other M4-M6 roadmap work.
The [store main promotion](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-public-store-main-promotion.json)
fast-forwards9f897a2 after both frozen-source CI jobs. All413 runtime inputs are
byte-exact in main. The active public-rootfs worktree is retained for its native
adapter and worker integration; owned local test resources are absent.

The [copy-fault main promotion](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-copy-fault-promotion.json)
fast-forwards0d1c6a8 after actual acceptance and unchanged-runtime CI binding.
The completed cold-boot [worktree is collected](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-copy-fault-worktree-collection.json):
all3770 tracked files are preserved in main; the directory and Git registration
are absent. All owned local test images/containers/volumes are absent. The
active public-rootfs worktree and useful caches remain.

The private M4 rootfs copy-fault follow-up is accepted on source e7a274f.
[Actual KVM/runsc46154766048](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-copy-fault-46154766048-archive.json)
passes33 groups with410 byte-verified inputs. At196608 of1073741824 target bytes,
the original supervisor is held through pidfd while its manager is killed;
restart reconnects the same supervisor, generation and source reference, and
source GC stays fenced until that original copy is acknowledged. A separate
supervisor is killed at327680 bytes; its unready target is positively collected,
its reference closes without a copy acknowledgement, and retry is refused.
Two successful fresh KVM targets retain independent writes after source-content
GC while the original source continues. All three original target references,
native/provider resources, content, quotas and fixtures are positively collected.
The [acceptance summary](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-copy-fault-acceptance-summary.json)
reuses CI46152295297 only after checking all408 production/runtime inputs byte
for byte against both source commits; that CI passed838 Rust/72 SDK tests across
both jobs. No production Rust or image recipe changed for this fault follow-up.
Two live targets use240-second fixture lifetimes; absolute expiry/collection
tests retain their existing deadlines. Pinned official Docker actions use
separate bounded GHA cache scopes for the guest and inspector images; this run
does not establish a cache speedup. Inspector death after an acknowledged result,
public rootfs operations, immutable templates, volumes and combined M4-M6
acceptance remain pending.

The private M4 two-target rootfs cold-boot increment is accepted on source9e0b37c.
[Actual KVM/runsc46152336903](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-coldboot-46152336903-archive.json)
passes31 groups with409 byte-verified inputs. One Rust-captured/inspected disk
starts two distinct jailed VMMs and disk inodes with fresh execution state. The
targets continue and write8000001/8000002 independently after source-content GC,
while the original source continues. Exact retry keeps the original targets;
changed kind/reference/operation and recreation of spent targets are refused.
The protected file default stays256 tasks while both admitted targets run32.
Native processes/cgroups/roots, target references, source content, provider
resources, quotas and fixtures are positively collected. [Full CI46152295297](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-coldboot-ci-46152295297.json)
passes both jobs on the same source, with408 inputs and838 Rust/72 SDK aggregate
passes. The [acceptance summary](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-coldboot-acceptance-summary.json)
retains the failed first run and scoped collection records. Cold-boot copy-time
manager/supervisor death, acknowledged-result inspector death, public rootfs,
templates, volumes and combined M4-M6 acceptance remain pending.
The [main promotion](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-coldboot-main-promotion.json) fast-forwards
2925bb6 after both frozen-source gates. The active cold-boot worktree remains for
the copy-time fault follow-up; all owned local test images/containers/volumes are
absent and useful build caches are retained.

The implementation uses separate
durable source references, shared-mutex descriptor handoff, production Rust disk
materialization and original native collection receipts. It keeps memory claims
and prepared-image inputs separate. See [the private contract](rootfs-coldboot.md).
The [Linux checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-coldboot-linux-copies.json) pass format,
strict native/images all-target clippy and21 focused tests, including shared
handoff and actual local two-copy GC fences/independent writes. Their guest and
inspector receipts remain synthetic. The exact local check image is positively
[collected](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-coldboot-copies-image-collection.json). The initial
argument-wiring and strict-lint failures are retained separately. Full frozen
Windows/workspace CI and actual fresh KVM acceptance are pending; no new public
capability is registered. The final guard also refuses an apparently successful
retry when a rootfs target was collected before ever acknowledging Ready.
[Final Windows checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-coldboot-windows-final.json) pass format,
strict workspace/all-target clippy,333 Rust and36 SDK tests; [final Linux checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-coldboot-linux-final.json)
pass strict native/images all-target clippy and21 focused tests. Both bind the
same408 runtime inputs. The final check image is positively
[collected](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-coldboot-final-image-collection.json).
The [first actual run46150669306](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-coldboot-46150669306-archive.json)
retains21 completed groups and409 verified inputs, then refuses the first target
before its VM allocation: the protected guest file defaults to256 tasks, while
the original source and requested target use32 through the trusted kernel boot
argument. The draft incorrectly required those independent values to match.
All owned VM/provider/disk/quota/fixture collection is Complete. Admission now
keeps file integrity/boot pins separate from target resource limits; the existing
host admission, kernel argument and observed guest/cgroup checks still enforce
the target's limit. A new local regression checks32 against the unchanged256
file default and still rejects changed protected file/config pins. This Rust
correction needs new source-bound local, full CI and actual KVM gates.
[Corrected Windows checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-coldboot-windows-limits.json) pass
format, strict workspace/all-target clippy,333 Rust and36 SDK tests. [Corrected
Linux checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-coldboot-linux-limits.json) pass strict all-target
native/images clippy and22 focused tests on the same408 runtime inputs. The exact
check image is [collected](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-coldboot-limits-image-collection.json).
The [PID-default diagnosis](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-coldboot-pid-default-diagnosis.json)
binds the actual failed report and unchanged kernel/guest enforcement source.
The [pinned OpenSandbox comparison](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-coldboot-upstream-snapshot-reference.json)
separates persistent artifact/restore configuration from requested target limits;
GoldenHoop validates its own kernel and guest behavior independently.

The private M4 durable Rust isolated-inspector parent and `rootfs_validate` are
accepted on frozen sourced82fa05. [Actual KVM/runsc46147252006](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-inspector-parent-46147252006-archive.json)
passes27 groups and verifies404 source inputs. The primary disk reaches Ready
only after exact original host/container/volume collection. Actual SIGKILL stops
the original manager at authorization_dispatched before an acknowledged result;
recovery collects the same objects, discards unacknowledged output and keeps the
disk Captured without replay. The original source counter advances45 to1428.
All owned native/provider resources, source/captured disks, quota and fixtures
are positively collected. [Full CI46147216515](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-inspector-parent-ci-46147216515.json)
passes both jobs on the same source, with405 byte-verified inputs and835 Rust/72
SDK passes across jobs. The [acceptance summary](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-inspector-parent-acceptance-summary.json)
retains prior failures and scoped cleanup evidence. This run does not cut the
producer after an acknowledged result; that branch still requires actual fault
coverage. Fresh cold boots/public rootfs/templates/volumes and complete M4-M6
remain pending.

The [main promotion](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-inspector-parent-main-promotion.json)
fast-forwards5ff94b4 after both frozen-source gates. The completed inspector
worktree is [collected](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-inspector-parent-worktree-collection.json):
all3736 tracked files remain in the identical committed tree/main, with333
CRLF/LF-only checkout differences verified; its directory and Git registration
are absent. The owned local containers, images and volumes are also absent.
The active cold-boot worktree and useful shared caches remain.

The original operation is persisted in the captured disk's
record under the existing exclusive object lock, with immutable provider/host,
request, producer, container and host-process identities. The parent uses a
never-started input seeder and actual runsc, and requires positive original
process/cgroup/container/volume collection before Ready. Pending inspection
fences disk GC; recovery does not replay authorization or adopt unacknowledged
output. See the [parent contract](rootfs-inspection-parent.md).
The [initial integrated Linux check](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-inspector-parent-linux-store-initial.json)
passed native/images strict all-target clippy and15 existing rootfs tests; that
source precedes the new inspector-journal regression and gate wiring. Both
initial check images are positively
[collected](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-inspector-parent-store-initial-image-collection.json).
The [final Windows checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-inspector-parent-windows-lines.json)
pass format, strict workspace/all-target clippy,333 Rust and36 SDK tests. The
[final Linux checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-inspector-parent-linux-lines.json) pass
native/images strict all-target clippy and all16 rootfs tests with two threads.
Both bind the same405 current runtime inputs. The new local file/process test
fences GC for an unfinished parent and refuses foreign provider/disk/container
identities or a self-reported result without an original host receipt. Its
inspector state is synthetic; actual runsc remains a separate gate.
The earlier [parallel](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-inspector-parent-linux-bound.json) and
[serial](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-inspector-parent-linux-serial.json) runs retain their
15-second SIGKILL fixture deadline failures. Serialization alone did not resolve
the last failure. [Instrumentation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-inspector-parent-capture-deadline-diagnostic.json)
measured a231021352-byte test binary and7.95 seconds before capture even began.
The [Cargo profile review and comparison](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-inspector-parent-upstream-test-profile.json)
uses line tables while retaining debug assertions and overflow checks. The
[actual same-cut diagnostic](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-inspector-parent-capture-lines-diagnostic.json)
then reaches acknowledged capture in7.643 seconds with a68524984-byte binary;
the original15-second deadline and all fault assertions remain unchanged.
Final and diagnostic check images are
[collected](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-inspector-parent-lines-image-collection.json).
[CI46143689607](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-inspector-parent-ci-46143689607.json) passes
both Windows/Ubuntu jobs, including static musl checks, on42ee741. All405 inputs
match both final local reports;832 Rust and72 SDK passes are aggregate counts.
The [first actual run46143754573](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-inspector-parent-46143754573-actual.json)
stopped at the source-recovery fixture before inspector execution. Its poll
awaited guest recovery and settled disk I/O but omitted the separately published
supervisor hold-release acknowledgement. The fixture now waits for all three
while continuously asserting the original source owner/process/supervisor.
Inspector completion likewise waits for final Ready after I/O settlement when
a result was acknowledged. [Failed-run collection](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-inspector-parent-46143754573-archive.json)
is Complete, including source disks, native processes/cgroups and provider resources.
This harness-only correction leaves all405 compiled runtime inputs unchanged;
the source-verified full CI remains applicable to that harness-only correction.
The [second actual run46145448266](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-inspector-parent-46145448266-actual.json)
passes source recovery/capture but rejects its never-started seeder's Docker
configuration before upload or inspector launch. The report's legacy Complete
cleanup flag is incorrect for provider resources: native VM collection succeeded,
but inspector container/volume reconciliation failed and provider absence was not
established. Preserve that raw failed evidence and the
[corrected assessment](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-inspector-parent-upstream-docker-defaults.json).
An [actual local never-started fixture](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-inspector-parent-docker-defaults-probe.json)
reproduces Moby's omitted false mount ReadOnly and null empty Cmd, then positively
collects its exact container/volume. The validator now normalizes those equivalent
defaults, reuses the prepared-image mount checks and reports differing field names.
Three regression tests retain rejection of writable inspector input, runc fallback,
injected commands and extra host mount options. Final collection now also requires
positive rootfs disk/container/volume proof; failure retains the owned fixture and
actual provider configuration. The Rust correction requires new source-bound local,
full CI and actual runsc/KVM gates; the earlier CI does not cover it.
The [corrected Windows checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-inspector-parent-windows-defaults.json)
pass format, strict workspace/all-target clippy,333 Rust and36 SDK tests. The
[corrected Linux checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-inspector-parent-linux-defaults.json)
pass strict native/images all-target clippy and19 focused tests, including the
three Docker boundary regressions. Both bind the same405 runtime inputs. The
exact local check image is positively
[collected](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-inspector-parent-defaults-image-collection.json).
No new public capability, cold boot, template or complete M4-M6
support is registered by this private increment.

The private M4 Rust manager-owned rootfs capture/source-recovery increment is
accepted on frozen source9f181dc. [Actual KVM/runsc run46138925571](https://github.com/mark0-cn/GoldenHoop/actions/runs/46138925571)
passes23 groups, including all8 new rootfs groups. The original manager is
SIGKILLed after an acknowledged VMM pause; its durable source hold survives, and
reconciliation recovers the same supervisor/VMM without replaying the incomplete
copy. A new complete capture publishes an independent disk, explicitly resumes
and thaws the original source, preserves exact retry, and leaves the original
counter writer running. The Rust-published disk passes actual runsc inspection
with pinned agent/init/config bytes and a copied counter. That inspector parent
is still test code. [The400-input report](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-producer-46138925571-actual.json)
and [source archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-producer-46138925571-archive.json) record
Complete VM/process/cgroup, execution, disk quota and fixture collection.
See the [capture contract](rootfs-capture.md).
The [first actual KVM run46137587676](https://github.com/mark0-cn/GoldenHoop/actions/runs/46137587676)
reached the original-manager SIGKILL and authenticated reconnection to the same
paused VMM. Its durable rootfs hold remained intact, but the ordinary pause
adapter replaced the supervisor's typed InvalidState rejection with generic
BackendUnavailable. The [failed source-bound report](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-producer-46137587676-actual.json)
records that exact assertion and Complete VM/process/cgroup/fixture collection.
Pause/resume adapters now preserve authenticated typed supervisor rejections;
transport or identity uncertainty still fails closed. Corrected-source local,
full CI and actual KVM evidence are separately retained from that failed run.
[Final focused Linux checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-producer-linux-rejection.json) pass
strict native/init all-target clippy and32 tests, including original VMM-control
intent, source inode substitution and dead-source collection. Source pause and
resume intent/observations are durable; ambiguous controls retain the original
source hold and are not silently replayed. The
[Windows checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-producer-windows-rejection.json) pass format, strict
workspace/all-target clippy,333 Rust tests and36 SDK tests. Both bind the same403
current runtime inputs. Earlier30/31/32-test runs and initial compilation/lint
failures remain separate. Exact check images/containers are
[collected](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-producer-rejection-image-collection.json), including
superseded images. [CI46138895448](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-producer-ci-46138895448.json)
passes Windows/Ubuntu format, strict workspace/all-target clippy, workspace/SDK
tests and Linux static musl checks on the corrected source. All403 inputs match
both local checks and the published commit;831 Rust and72 SDK passes are
aggregate counts across jobs. [Component acceptance](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-producer-acceptance-summary.json)
binds those checks, actual KVM/runsc, upstream review and exact owned collection.
The [verified fast-forward](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-producer-promotion.json) places
acceptance commit1838637 on main after both source-bound gates passed. Local and
published main are byte-identical for all403 runtime inputs. The next isolated
Rust inspector-parent implementation continues in its own active working copy;
its draft checks do not extend this component's accepted scope.
The completed producer working copy is now [collected](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-producer-worktree-collection.json):
all3700 tracked files remain in the identical committed tree on main, with333
checkout-only CRLF/LF differences explicitly checked. Its directory and Git
worktree registration are absent. The active inspector copy and shared build
caches are retained; no unrelated Docker or user resources were removed.
The earlier [CI46137560090](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-producer-ci-46137560090.json)
remains distinct pre-correction evidence. Native rootfs public
capabilities, product isolated-inspector transport, cold boot, volumes/templates
and complete M4-M6 remain unaccepted.

The private M4 disk-content/store increment adds a separate Rust rootfs manifest, independent sparse
disk production and persistent content store. Capture identity, boot/protected
assets, source image, inspector inventory, logical quota and original
producer/VMM identities are recorded before effects. A disk inode receipt is
persisted before naming; exact recovery preserves failed/unconfirmed reservations
and never implicitly freezes/thaws a guest. Ready requires explicit source
recovery and pinned isolated inspection. See the
[component contract and remaining integration](rootfs-content-store.md).
[Focused Linux checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-store-linux-bound.json) pass strict
native all-target clippy and17 tests with real files and actual SIGKILL cuts
before naming, after naming and after Captured metadata. Transposed capture
records are refused before inspection or collection effects. The earlier15/16-test
runs and initial lint failures remain separate evidence. Superseded and final
test images/containers are confirmed absent in their
[collection](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-store-bound-image-collection.json)
[records](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-store-superseded-image-collection.json).
[Full Windows checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-store-windows-bound.json) pass format,
strict workspace/all-target clippy,333 Rust tests and36 Python SDK tests. Windows
and focused Linux bind the same401 current runtime inputs. An intermediate
Windows check passed its tests but was invalidated by the Linux capture-ID
binding correction; the unchanged-source follow-up is the accepted local check.
[Full CI46133505657](https://github.com/mark0-cn/GoldenHoop/actions/runs/46133505657)
passes Windows/Ubuntu workspace format, strict all-target clippy, tests/SDK
contracts and the Linux static musl checks, with all401 inputs verified in
[the archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-store-ci-46133505657.json). Its826 Rust and72
Python passes are aggregate counts across jobs. The
[component acceptance](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-store-acceptance-summary.json) binds
the final local checks, full CI, upstream review and exact image/container
collection. The active rootfs working copy continues into capture/coordinator
integration, retaining its useful workspace compilation cache.
The accepted disk-content increment is [fast-forwarded](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-store-promotion.json)
to main at8ebcb09 after all401 inputs matched local and published source. Exact
test images and containers are absent; the working copy remains active for the
authorized rootfs coordinator/cold-boot work.
Synthetic guest/inspector receipts in these file/process tests are not actual
KVM/runsc evidence. Native manager capture/inspection orchestration, new cold
boots, public rootfs operations, volumes/templates, remaining memory coverage
and complete final M4-M6 acceptance remain required.

The private M4 guest ext4 freeze/thaw component is accepted. It implements
barrier, exact source-generation/root-descriptor receipts, permanent thaw intent,
cross-kind exclusion and original-operation recovery after lost replies. It uses
Linux UAPI ioctl encoding plus the portable libc statvfs ABI. A failed freeze or
thaw preserves Unknown/fenced state; dropping an RPC never reopens workloads.
See the [implementation and targeted KVM contract](guest-rootfs-barrier.md).

[Focused GNU Linux](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-capture-linux-final.json) and
[static musl](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-capture-musl-final.json) each pass strict
native/init all-target clippy and27 tests, including real Unix-socket transport
contracts. [Full Windows checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-capture-windows-final.json)
pass format, strict workspace/all-target clippy,331 Rust tests and36 SDK tests.
All three checks bind the same396 current runtime inputs. The exact GNU/musl
check images and their containers are [absent](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-capture-check-images-collection.json),
including the [superseded GNU image](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-capture-initial-image-collection.json).
These local checks are not KVM freeze or cold-boot evidence. The initial ABI
compile failure and superseded
20-test GNU follow-up are retained separately.

[Full Windows/Ubuntu CI46128461372](https://github.com/mark0-cn/GoldenHoop/actions/runs/46128461372)
passes with all396 inputs verified against the candidate. Its
[archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-capture-ci-46128461372.json) records813 Rust and72 Python
passes across jobs (aggregate counts). Actual KVM46128488173 passes the six guest
baseline groups, four driver groups and the first five new rootfs groups:
real original-root freeze/clean superblock, exact retry/refusal, independent
copy, explicit source thaw and continuing writer, and actual runsc boot-asset
inspection with independent copied counter data. The
[failed gate archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-barrier-46128488173-archive.json) binds391
source files and Complete VM/cgroup/fixture/container/volume/image collection.
The failure is the new harness's Cancel response assumption: it expected Ok
while the existing agent protocol returns an execution that may still be
Running/Pending. The correction follows the existing native barrier contract,
requiring that same ID to become Cancelled/Complete before the remaining
memory-exclusion/lost-reply controls. Production Rust is unchanged.

[Actual KVM/runsc46129726218](https://github.com/mark0-cn/GoldenHoop/actions/runs/46129726218)
now passes all22 guest/driver groups, including all seven new rootfs groups.
Its [archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-barrier-46129726218-archive.json) verifies391
source inputs. The original writer advances after explicit source thaw, the
independent copied counter is read inside the actual runsc inspector, and its
disk digest stays fixed while the source continues. Cancellation is observed as
Cancelled/Complete. Sync-only memory barriers remain separate; dropped freeze
and thaw replies reconcile the original operation and never refreeze a spent ID.
VMs, cgroups, fixtures, inspector processes, containers, volumes and exact owned
workflow images are confirmed collected. The
[component acceptance](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-barrier-acceptance-summary.json) binds
local checks, full CI, actual KVM/runsc and retained failure evidence. The Python
disk copy remains test construction. Production Rust capture/storage and
inspection orchestration, fresh independent cold boots, public rootfs operations,
volumes, immutable templates, remaining memory coverage and combined M4
acceptance remain required, together with complete M5-M6.

The accepted guest-barrier increment is fast-forwarded to main at87afb4b. Its
owned working copy is [collected](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-capture-worktree-collection.json)
only after all28 changed files were byte-exact against published main. Both the
directory and Git worktree registration are positively absent; source, evidence,
the candidate branch and useful caches remain.

[Actual runsc46124741317](https://github.com/mark0-cn/GoldenHoop/actions/runs/46124741317)
accepts the private read-only rootfs inspector at8a776b9: all18 groups pass with377
byte-verified inputs and Complete collection. The separate trusted transport
preflight also passes. All19 actual Rust-builder host processes and their owned
cgroups are absent; the preflight process/cgroup, owned containers, volumes,
temporary files and exact workflow images are collected.

[Full Windows/Ubuntu CI46122257413](https://github.com/mark0-cn/GoldenHoop/actions/runs/46122257413)
passes at eac0525; all394 runtime inputs match the accepted component. The
[acceptance summary](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-inspection-acceptance-summary.json) binds
its raw reports, source proofs, Windows329/SDK36, focused Linux15, local follow-up
and cleanup evidence. This accepts only the isolated inspection component.
Production Rust rootfs orchestration, bounded filesystem freeze/thaw, source
recovery, independent storage, fresh KVM clones, public operations, volume
snapshots, templates, remaining memory coverage, clock review, combined M4 and
complete M5-M6 remain required.

The exact rootfs-inspection development worktree and its Git registration are
now absent after all37 changed source/evidence files matched published main.
The [collection receipt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-inspection-worktree-collection.json)
retains its owner, accepted commit/tree and file digests. Source, useful caches
and the candidate branch remain available.

## Earlier inspector development notes

These notes retain failed/pending candidates. The source-verified component
acceptance above is the current status.

The next M4 increment adds a private Rust read-only ext4 inspector with separate
disk request/result/inventory and operation-specific authorization. It requires
clean/full-length content, read-only fsck, protected physical parents, exact
agent/init metadata/content and trusted expected guest configuration. It checks
input bytes again and accepts only confirmed tool/staging collection. See the
[component contract and upstream evidence](rootfs-inspection.md).

[Windows checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-inspection-windows-final.json) pass format,
strict workspace/all-target clippy,329 Rust tests and36 SDK tests.
[Focused Linux checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-inspection-linux-corrected.json) pass
strict image-builder clippy and15 tests. Both and the actual static
[builder image](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-inspection-builder.json) freeze the same394
inputs. The first Linux lint failure is retained separately. The initial Windows
run passed its checks but overlaps that Linux correction, so it is superseded
by the byte-frozen final report.

The first actual component fixture passed clean-disk/digest/config checks but
failed to mutate a read-only copied disk. debugfs exited0 without changing it;
the [failed report](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-inspection-runc-initial.json) preserves the
observation and Complete owned resource collection. The corrected fixture grants
only its own copy write permission and requires an observed disk digest change
before testing rejection. A second [failed fixture report](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-inspection-runc-corrected.json)
passes14 groups but a superblock-counter edit does not establish the intended
inconsistency. The final fixture uses an actual mismatched inode link count and
requires fsck failure. Unknown guest fields must reach the JSON parser rather
than fail on fixture file permissions. The [focused local runc follow-up](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-inspection-runc-focused.json)
passes seven groups, including both corrected controls, truncated/corrupt disks
and actual TERM during4GiB inspection. Inputs remain unchanged and owned tools,
staging, containers, volumes and temporary files are collected. The exact
[check image](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-inspection-check-image-collection.json) and
[builder image](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-inspection-builder-image-collection.json) are absent.
This is explicitly development evidence, not production-runsc acceptance.

Candidateeac0525 starts full Windows/Ubuntu CI46122257413. Its first runsc gate
46122291578 is explicitly cancelled while superseding the fixture; its exact
resource-collection step succeeds, as recorded in the [cancellation receipt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-inspection-runsc-candidate-cancelled.json).
The [full Windows/Ubuntu CI46122257413](https://github.com/mark0-cn/GoldenHoop/actions/runs/46122257413)
passes, with all394 runtime inputs matching the current candidate. The
[CI archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-inspection-ci-46122257413.json) records806 Rust and72
Python passes across its jobs (aggregate counts, not distinct tests).

Actual runsc46122701340 builds the source image but stops before dispatching its
first builder: the new Python fixture compares unprefixed capability spellings,
where Docker returns CAP_CHOWN and the other CAP_ forms. The existing Rust parent
already normalizes these names. The [failed artifact](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-inspection-46122701340-runsc-failed.json)
preserves the original source and Complete cleanup. The corrected fixture applies
the same exact-set normalization and records its observed placement before any
assertion. The [permission contract](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-inspection-permission-contract.json)
observes a real never-started Docker container with CAP_ names and passes six
unsafe-config refusals; its exact container is absent. Production Rust is
unchanged. Runsc46123585919 then stops before dispatch on the fixture's assumed
StdinOnce=false. Docker CLI deliberately sets true for interactive creation;
the [original artifact](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-inspection-46123585919-runsc-failed.json)
again confirms Complete cleanup. The component fixture now checks and records
that exact one-attachment CLI setting and keeps its sole writer open through
confirmed exit. It makes no production-parent reconnection claim; the existing
Rust tar parent uses false through its direct API.

A trusted fixed-shell preflight now runs before the static build, checking the
same actual placement, private transport, host cgroups and collection. It is
explicitly not Rust authorization or disk validation. The initial local
[transport attempt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-inspection-local-transport.json) reproduces
the mismatched assumption; the [final local preflight](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-inspection-local-transport-final.json)
passes actual one-line handoff/exit and Complete collection. The workflow will
require actual runsc host observations before spending time compiling Rust.
The final full production-runsc component gate remains pending.
No rootfs snapshot/template capability is advertised by this increment.

[Actual public memory KVM46116996541](https://github.com/mark0-cn/GoldenHoop/actions/runs/46116996541)
passes all14 groups, including eight public groups, atbfd6992 with399 verified
source inputs and Complete collection. The capability probe recovers an observed
metadata-busy read while retaining its original capture. Public SDK/CLI retry,
source fencing/collection, foreign-generation refusal, exact new-target grants,
manager SIGKILL/worker reconnect, original VM/retained-task identity, RAM/disk
continuation, normalized events and separate retained cancellation all pass.
The RAM job explicitly Succeeds with exit0/Complete; the other job becomes
Cancelled/Complete. All eight VM generations, three checkpoint object/quota
receipts, export container, fixture and exact workflow image are absent.

[Full Windows/Ubuntu CI46113974631](https://github.com/mark0-cn/GoldenHoop/actions/runs/46113974631)
passes at63ff6d1; all392 runtime inputs match this candidate byte-for-byte.
The [acceptance summary](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-public-memory-acceptance-summary.json) binds
the actual reports, local Windows326/SDK36 and focused Linux14 checks, source
proof and explicit remaining scope. This accepts the tested configured-baseline
public memory path. Prepared-image continuation, additional retained state and
failure/pressure coverage, rootfs/volume snapshots, templates, clock review,
combined M4 and complete M5-M6 remain required. The next
[rootfs/template contract](native-rootfs-templates.md) remains planned work.
One historical failed-test directory remains separately uncollected after an
automatic approval rejection; this gate does not establish its absence.

The exact clean memory-development worktree is now absent, including its Git
registration, after all97 changed source/evidence files matched the published
main checkout. The [collection receipt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-memory-profile-worktree-collection.json)
retains the verified owner, source tree and file digests. Useful caches and the
candidate branch remain available.

## Earlier candidate development notes

These notes preserve earlier candidate and pending states. The source-verified
acceptance above is the current baseline status.

The earlier candidate corrected transient checkpoint metadata contention. A real
Linux file-lock regression fails on the previous code with WouldBlock/os11 while
a quota writer or Ready publisher owns its original lease. It closes the exact
writer/filesystem fixture before asserting the failing baseline. Quota and job
lock contention now return a bounded retryable BackendUnavailable; owner/intent
checks and non-contention failures are unchanged. The native probe only repeats
inspection of its original capture under the existing120-second capture deadline.
It records bounded observation errors and its durable current step, while still
requiring verified Ready content and positive source/target/object collection.
The earlier speculative40-second source-removal loop is removed; raw private
collection diagnostics remain.

Actual run46112334249 still fails before target allocation with empty source
collection error history, so that earlier removal hypothesis is not established.
Its [archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-memory-public-46112334249-archive.json) verifies399 inputs
and Complete VM/object/fixture collection. CI46112316672 passes on the preceding
22555cf candidate with392 verified inputs; it does not validate the new contention
correction. Final corrected [Windows checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-memory-probe-inspection-validation-windows-final.json)
pass326 Rust/36 SDK tests with format and strict workspace/all-target clippy.
[Focused Linux checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-memory-probe-inspection-validation-linux-final.json)
pass14 tests including the actual lock regression plus strict native/control
all-target clippy. Both freeze the same392 current inputs. The exact owned image
and its containers are absent. [Complete Windows/Ubuntu CI46113974631](https://github.com/mark0-cn/GoldenHoop/actions/runs/46113974631)
passes on63ff6d1 with all392 inputs verified. [Actual KVM46113997910](https://github.com/mark0-cn/GoldenHoop/actions/runs/46113997910)
then completes its native RAM probe after one recorded metadata-busy observation:
checked/collected=true, step=verified and positive object/quota collection. Its
later public flow waits for a second ordinary command to run concurrently with
the first, contrary to the existing per-sandbox serialization contract. The
[corrected harness](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-memory-public-serialized-command-validation.json)
uses separate source/restore pairs for RAM success and retained cancellation.
All399 source inputs match and collection is Complete. The next actual
[run46115453629](https://github.com/mark0-cn/GoldenHoop/actions/runs/46115453629)
passes public capture/source collection, foreign-generation refusal, SDK/CLI
restoration and exact target grants. After real manager SIGKILL, authenticated
Running recovery retains the same target/supervisor/VMM; the harness incorrectly
requires that surviving supervisor to be a direct child of its new manager.
The [reconnection correction](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-memory-public-reconnection-validation.json)
keeps fresh-create parent checks and instead requires the prior-manager/config/
boot recovery chain, unchanged target identities, authenticated Running recovery,
live original kernel processes, exact cgroups/paths and original VMM parenthood.
Ten pure-checker negative controls pass; their synthetic kernel portions remain
distinct from the required new KVM run. All399 inputs match and collection is
Complete. The full public gate remains pending before main promotion. Runtime
inputs remain byte-for-byte identical to the passing392-input CI.
Rootfs/volume snapshots, templates, combined M4 and complete M5-M6 remain open.
The next [rootfs and immutable-template contract](native-rootfs-templates.md)
records the pinned OpenSandbox persistence/readiness comparison and required
cold-boot, independent-disk, version/reference and failure-recovery evidence. It
is planned work and adds no advertised capability.
The [inspection diagnosis](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-memory-probe-inspection-diagnosis.json)
separates the deterministic local defect from the older hardware reports whose
exact failed step was not recorded.

The [native memory capability probe](native-memory-capability.md) now performs a
real single-use continuation before advertising memory support. Its durable
intent owns the original source/capture/target across interruption; a completed
probe requires preserved guest RAM, disk, execution identity and positive VM and
snapshot-object collection. Reconnect only reuses exact same-boot/configuration
proof after fresh collection observations. Public target bindings now preserve
the expected captured native source generation, and temporary capacity/validation
pressure retains the same operation and one-use target for reconciliation.
Host artifact capability projection follows ordinary native creation.
RestoreSnapshot, RestoredExecution and SnapshotRestored are registered in the
schema export. A separate actual public memory KVM workflow checks SDK/CLI retry,
source fences, exact target grants, retained event/cancel mappings and manager
SIGKILL recovery. Final publication-source checks pass Windows326/GNU-root451 and Python36 on
identical392 frozen inputs, with formatting, strict workspace all-target clippy
and the GNU images-service release build. Schema generation resolves all93
references across76 components. Final musl21 checks, strict native/init all-target
clippy and four static component release builds also pass on those392 inputs.
CI46105933351 passes both OS jobs on implementation commit3286781. All five local
check tags and their owned containers are absent. Actual public KVM run46106322126
failed before target allocation; later cleanup found captured Ready content and
positively collected its source;
memory capability stayed absent. All399 reported source inputs match commit3286781,
and VM/object/fixture collection is Complete. A diagnostic candidate preserves
internal restore errors in the private probe receipt while public errors retain
their existing format. M4-M6 remain unaccepted. The
[implementation summary](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-memory-profile-implementation-summary.json)
binds the exact current reports, scoped image collection, initial diagnosis and
explicitly superseded pre-normalization checks.

The [public restoration bridge](public-snapshot-restoration.md) connects REST,
Rust/Python clients and CLI to one durable new target. SQLite v21 atomically
records target, operation, immutable intent and new public execution IDs bound to
retained agent executions. Inspect/events/cancel translate those IDs and compose
event offsets across another continuation. Activation requires an observed Running
target and every retained execution; an absent retained job never enters Start.
Restoration creation/retry requires an all-resource Write grant. New target reads,
operations and executions keep their own exact sandbox grant; a source grant does
not expand. The terminated source is not an ancestor of the target's new lifetime.

Target collection holds snapshot references until positive native closure. The
native manager serializes closure with target creation and retains a permanent
receipt even before a VM journal exists, fencing late restore and ordinary boot.
Unknown/lost closure replies preserve references and the original failure decision.
The exact target and operation survive worker/database reconnects and old-key
retries before profile/worker availability; another key cannot allocate a target.

Final exact-grant focused Windows36/GNU-root44 and Python36 pass on identical391
inputs. Full Windows325/GNU-root449 workspace checks also pass, with formatting,
strict all-target clippy, Python36 and the GNU images-service release build. The
review preserves M3's exact-resource policy and requires source-scoped creation
and new-target reads to be refused. Checks include actual SQLite v20
migration/reopen, cursor composition, public grants, loopback transport and CLI.
GNU-root also exercises actual native closure files and native-manager reconnect
without KVM; VM/agent observations remain synthetic. The fixture's failure-path
pool-close wrapper is included in the final source. The
[source/index audit](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-snapshot-restore-source-index-audit.json) binds391
Rust/manifest/Docker/Python inputs. The [development diagnosis](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-snapshot-restore-development-diagnosis.json)
retains initial test-premise failures, their corrections, the collected check image
and one failed-test directory whose cleanup command was rejected by automatic
approval review. That directory remains retained; collection is not Complete.
The [upstream review](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-snapshot-restore-upstream-review.json) compares
OpenSandbox's persisted Ready/backend/limit resolution with native continuation.
Scoped musl21, strict firecracker/init all-target clippy and four static component
release builds also pass on those391 inputs. All five owned check tags and their
owned containers are positively absent. The [implementation summary](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-snapshot-restore-implementation-summary.json)
binds final source maps, passing checks, superseded draft evidence and exact image
collection receipts. Overall temporary collection remains incomplete for the
automatically blocked failed-test fixture directory.

MemorySnapshot is advertised only after the actual probe described above passes;
configuration alone does not enable it. The bridge's source-bound evidence remains
distinct from the new actual public KVM/capability gate. Rootfs/volume snapshots,
templates, combined M4 and complete M5-M6 remain required.

The [public snapshot interface](public-snapshot-api.md) connects gateway capture,
stored reads, source-filtered cursor pages and durable deletion with Rust/Python
clients and CLI commands. All snapshot resources and capture/collection operations
inherit the original source grant, including cross-table UUID collisions. The
gateway validates authenticated private admission against the shared store and
returns only public stored metadata. Exact capture retries survive a retired
worker or unavailable profile; changed content conflicts without a new capture.

SQLite v20 records one immutable collection operation. Deletion races atomically
with the first dispatch marker; undispatched capture can cancel without backend
effects. Dispatched resources require the original source collection receipt.
Snapshot deletion never authorizes deleting the source. Source-bound native GC
and durable missing-record refusal converge without VM creation or Start.
Unknown/lost/foreign replies retain references and a Running collection operation;
positive collection clears backend authority atomically. Original capture outcomes
remain intact, and unpublished captures superseded by deletion become Cancelled.

Same-source targeted checks pass Windows27/GNU27 and Python33; the
[source/index audit](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-snapshot-api-source-index-audit.json) binds383 Rust,
manifest, Docker recipe and Python SDK/test inputs byte-for-byte. These checks
cover actual SQLite migration/reopen, public routing, private/client loopback HTTP,
CLI startup, source grants, cancellation/retry and collection recovery. VM/object
observations are synthetic. The [development diagnosis](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-snapshot-api-development-diagnosis.json)
preserves initial test dependency failures and a first-Store.open GNU initialization
failure before HTTP setup. Its underlying cause remains unconfirmed; the same
source targeted rerun passes without changing production pool limits/timeouts.
Full frozen-source workspace checks also pass Windows316/GNU-root438, including
formatting and strict all-target clippy; Windows Python33 and the GNU host release
build pass on those same383 inputs. Original transient initialization evidence is
retained independently and is not described as a confirmed fixed root cause.
Scoped musl21, strict firecracker/init all-target clippy and four static component
release builds also pass on those383 inputs. All three owned check tags and their
owned containers are positively absent. The [implementation summary](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-snapshot-api-implementation-summary.json)
binds the full source maps, validation reports, retained failures and collection
receipts; no new KVM acceptance is claimed by these interface checks.
The [upstream review](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-snapshot-api-upstream-review.json) records OpenSandbox
cleanup order, Kubernetes finalization and the pinned SQLx pool source contract.

Public restoration/execution bindings, actual public KVM/capability acceptance,
rootfs/volume snapshots, templates, combined M4 and complete M5-M6 remain active.
MemorySnapshot stays unadvertised; this interface does not weaken that boundary.

The [durable capture outcome increment](capture-outcomes.md) adds permanent,
source-bound native refusals for the dispatch-marker-before-send window and
pre-reservation failures. Reconciliation holds the original VM mutex, checks its
unchanged owner and capture hold, and recovers exact metadata under the store
quota lock. New admission sidecars bind incomplete reservations without changing
legacy job headers. Existing reservations remain inspection-only. A durable
refusal prevents late or legacy submissions from dispatching the same capture ID.
SQLite v19 stores its private immutable receipt and atomically settles Failed /
Cleanup Complete with fence release; it does not collect or acknowledge removal
of the healthy source. Plain NotFound, uncertain writers, foreign bindings and
unbound legacy partial mutexes retain uncertainty rather than granting closure.

Full Windows304 and GNU-root426 workspace checks pass on identical356 inputs,
including formatting and strict all-target clippy; GNU host release also builds.
Scoped musl21, strict firecracker/init all-target clippy and four static component
release builds also pass on those356 inputs. All three owned check tags are
positively absent. The [implementation summary](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-capture-outcomes-implementation-summary.json)
binds the complete source maps, validation reports and collection receipts.
Focused GNU-root31 exercises12 storage,5 native projection,8 worker and6 snapshot
database checks. Actual root-owned files, child SIGKILL, v18-to-v19 migration,
database reopen, lost replies, source mismatch, old-key immutability and producer
slot release are covered; VM/backend observations are synthetic. The earlier
Windows focused14 uses the earlier source map and remains separate. Both original
native compile failures and exact failed-tag absence are retained in the
[diagnosis](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-capture-outcomes-development-diagnosis.json). No production
permission, deadline or ownership condition was weakened. The
[upstream review](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-capture-outcomes-upstream-review.json) pins OpenSandbox
convergence and Temporal duplicate-ID policy source; GoldenHoop's permanent
source/metadata refusal proof remains its own requirement.

This is private implementation validation. Actual manager/worker KVM refusal and
public capture/restore/delete acceptance remain required. MemorySnapshot stays
unadvertised. Public target/execution identity bindings, actual capability probe,
rootfs/volume snapshots, templates, combined M4 and complete M5-M6 remain active.

The [worker memory-capture bridge](snapshot-worker.md) adds authenticated private
admission under the ordinary source RPC mutex, pure driver preflight and read-only
exact retries after source/backend retirement. Durable dispatch distinguishes the
first capture from inspection-only recovery. Native bound inspect/collect verifies
the original installation/source/generation/request; verified Ready projection
keeps private native data out of public payloads. Persisted producer occupancy
outlives a Pending RPC task, retaining the original slot while ordinary unrelated
source work remains usable. Positive capture failure settles the operation Failed
before cleanup; source collection precedes object GC, cleanup retries retain the
original error, and polling cannot starve explicit termination/expiry.

The [implementation summary](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-snapshot-worker-implementation-summary.json)
binds identical353 inputs to full Windows302/GNU-root419 checks and scoped musl21
plus4 static guest releases. Formatting and strict all-target clippy pass. Seven
real SQLite/mutex/private-HTTP tests and three native projection tests cover the
new control path; backend observations are synthetic. The earlier targeted GNU14
report predates producer-slot refinement and is retained separately. All three
owned check tags are positively absent. Original pool-wait, test-binding lint and
old scheduling-expectation failures remain recorded. The corrected mutex test
keeps the admission future polled while observing its queued original lock; no
production pool limit/deadline was relaxed. The [upstream review](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-snapshot-worker-upstream-review.json)
records OpenSandbox status orchestration and the installed SQLx source contract.

This accepts the private implementation increment only. Actual source-bound
manager/worker KVM acceptance and definitive refusal/no-intent convergence remain
required: the marker-before-send window deliberately stays Unknown rather than
recapturing or claiming cleanup from NotFound. Public REST/CLI/Rust/Python paths,
target/public execution bindings and a complete actual profile probe are still
required before MemorySnapshot advertisement. Rootfs/volume snapshots, templates,
combined M4 and complete M5-M6 remain active.

The [public snapshot operation foundation](public-snapshot-operations.md) adds
domain/schema resources and SQLite v18 capture intent, idempotent operations,
original source identity, durable dispatch markers and source admission fencing.
Observed running command candidates persist independently of later source state;
they are not guest presence or replay authority. Ready references are immutable
and private. Original source collection atomically releases its admission fence
without claiming snapshot content collection. Work/RPC gates and ordinary
lifecycle reconciliation honor the fence; explicit termination and absolute
expiry can still collect the source.

The [implementation summary](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-public-snapshot-implementation-summary.json)
binds identical348 inputs to full Windows295/GNU-root409 checks and scoped musl21
plus all4 static guest releases. Formatting and strict all-target clippy pass.
All84 Store tests pass, including five new concurrent/persistent SQLite tests.
Both successful owned check tags and the initial failed host tag are positively
absent. Original E0716 fixture compilation and old-schema fixture failures remain
preserved. A subsequent Windows policy-suite failure did not reproduce in
same-source focused13/full295 rechecks; its assertion was lost by the old output
capture and its cause remains unverified. The observation helper now merges
stdout/stderr before hashing and saving the diagnostic tail. No Rust assertion or
production limit was changed for those rechecks.

This accepts the storage/admission increment only. SQLite runtime observations
are synthetic, and a SQL fence does not drain already accepted RPC effects.
Worker capture/restore/GC, public REST/CLI/Rust/Python interfaces, restored
execution identity bindings and actual public profile/KVM acceptance remain
required. MemorySnapshot stays unadvertised. Rootfs/volume snapshots, templates,
combined M4 and all remaining M5-M6 work stay active.

The independent [writer-ack cut46066555955](https://github.com/mark0-cn/GoldenHoop/actions/runs/46066555955)
passes9 groups/90 verified inputs at2f3a8a5 with Complete collection. Before
SIGKILL, UID10000 VMM19898/start76962 is actually running in the original owned
cgroup while both the native journal and store lack its writer receipt and no
pending writer acknowledgement exists. The native collector reaps that VMM,
collects the original root and both groups, then closes the original claim as
Unconfirmed with the original typed receipt; no Activated outcome or relaunch is
manufactured. Exact target quota/object GC reaches zero. The [cut acceptance](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-restore-cut-acceptance-summary.json)
preserves raw SHA256 `67cbda7e8c6764fd3a9cf717a456b41deab5f3a81d9fb957e4d7cbc96ca81b87`.
Fixture/export carrier and final owned image collection pass. CI46066467084
passes. Together with the separate12-group native restore acceptance below,
this closes the private manager restoration and missing-writer collection gaps;
public integration, templates and combined M4-M6 remain active.

The [targeted native restoration gate46065591115](https://github.com/mark0-cn/GoldenHoop/actions/runs/46065591115)
passes12 groups/90 verified runtime inputs at0caa8a7 with Complete collection.
Its6 new native groups prove supervisor-owned restore after client disconnect,
same-target retry and competing-intent refusal, original execution/RAM token
continuation after actual manager SIGKILL/reconnect, native collection after
actual restored-supervisor SIGKILL, and exact retry after object GC. CI46065566837
passes. The [acceptance](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-managed-restore-acceptance-summary.json)
preserves raw SHA256 `12025b9962ebbe9e748df8329cfa6fdbb79a599cb7a3634dc04bee55f110d11a`.
Fixture/export carrier absence and exact owned image collection pass. The
independent pre-writer-ack cut46066555955 passes9/90/Complete as above.
Public snapshot/session integration, templates and full M4-M6 remain
active; this targeted gate does not repeat the retained full70-group contract.

The [native restoration writer-cut workflow](native-managed-restoration.md)
adds a separate actual live-VMM/pre-writer-ack SIGKILL contract. Its observer uses
path-filtered strace delay only, exact pidfds and original cgroup identities;
the Rust collector must prove absence and persist Closed/Unconfirmed rather
than Activated. Python AST3 and all344 unchanged Rust inputs are verified by the
[harness report](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-restore-cut-harness-validation.json). The separate
actual cut now passes9/90/Complete. Native manager gate46065591115 passes as above.
Full hardware regression remains a stage gate.

The private [native manager restoration](native-managed-restoration.md) increment
adds immutable target admission, supervisor-owned continuation leases and original
collector receipts for a lost writer acknowledgement. Exact completed retries
keep the original handle even after object GC; competing targets and ordinary
boot conflict. No public MemorySnapshot capability is registered.

Its complete Windows290/GNU-root404/musl21 plus4 static releases pass on the same344
source inputs. The [implementation summary](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-managed-restore-implementation-summary.json)
records exact checks and collection receipts. The new actual child SIGKILL/root
test uses synthetic native collector/cgroup acknowledgements; it is not a KVM cut.
All successful local check tags and all5 failed tags are positively absent.
The separate targeted native hardware workflow passes12/90/Complete. Prepared images,
public snapshot/session bindings, templates and combined M4-M6 remain open.

The strengthened [continuation gate46060867499](https://github.com/mark0-cn/GoldenHoop/actions/runs/46060867499)
passes70 groups/384 source inputs at9a77320 with Complete collection. Its external
sample observes the full268,435,456-byte readonly RAM backing while UID10000 VMM
PID22511/start144268 is live; both identities match Rust's authenticated target.
The [live-backing acceptance](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-continuation-live-backing-acceptance.json)
preserves raw SHA256 `e2f0f1b889274401eaf20d3e41be9f97397d1cbadffa583bc7e327eda92c49e3`.
Fixture/export carrier absence and final owned image collection pass.
CI46060754522 passes. This closes the earlier independent sampling gap while
preserving its original raw observation. Native-manager/public restoration,
templates and full M4-M6 remain active.

At c7fbfce, the [actual continuation gate46057014437](https://github.com/mark0-cn/GoldenHoop/actions/runs/46057014437)
passes70 groups/384 source inputs with Complete collection. It retains manager
capture64 and proves a source-absent fresh VMM resumes the original captured
execution and RAM token without Start replay, transfers frozen authority, refuses
old scope, preserves snapshot objects, collects the target and refuses relaunch.
CI46056911259 passes. The [acceptance summary](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-continuation-acceptance-summary.json)
preserves raw SHA256 `7038b276c6942b885fc05b70718fadb6ce4c8a5ae8f5d30e8bb588c110a60815`.

The external permissions observer sampled a partial27,787,264-byte file during
copying; the memory object is268,435,456 bytes. That sample cannot independently
establish live/full backing protection. Rust post-load full-length/hash/protection
checks and retained execution passed. The strengthened observer requires full
manifest length and live UID10000 VMM PID/start matching the authenticated target.
The independent fresh70-group acceptance above now supplies that observation.

The [exit correction](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-manager-exit-upstream-diagnosis.json) separates
exact descriptor waits from full live-service authentication. Windows290/GNU402/
musl21 checks bind identical342 inputs; all3 check images and both failed tags
are absent. Original39-group Failed/Complete and41-group Failed/Unknown reports
remain unchanged. Manager deletion and all4 managed capture groups pass at c7fbfce.
Earlier private capture47ac2cc60/377/Complete and authority6c32d1a55/371/Complete
remain retained.

Native persistent manager/supervisor restoration, public snapshots and execution/
session rebinding, rootfs/volume snapshots, templates, combined M4 and complete
M5-M6 remain active. The private manager restoration implementation and its
separate actual recovery/collection gates are accepted above; public integration
remains required.

Native public selected-image placement and private protocol2 quiescence remain independently accepted at376328c: actual KVM placement53/366 inputs and barrier52/365 inputs both pass with Complete collection; CI46009520892 also passes. Protocol3 and private full capture have their separate acceptance above. Host restore authority, public snapshots/templates, combined M4 and complete M5-M6 remain active.

## M4 private capture, manager capture and continuation evidence

- The source-bound [capture acceptance](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-checkpoint-capture-acceptance-summary.json)
  records all60 actual groups at47ac2cc. Five new groups verify an actual frozen,
  paused full snapshot, three independently persisted objects, a guest RAM cookie
  and physical drive payload after source VMM/root/cgroup collection, quota refusal
  preserving source health, corrupt owned content refusal, and exact Rust object
  GC/reservation release. Fixture/export carrier absence and final owned image
  collection pass. The separate build-only report verifies341 inputs with zero
  runtime groups; it is not acceptance. Actual runtime verifies377 inputs.
- New [manager jobs](native-managed-checkpoints.md) own capture sessions, source VM
  guards and a single worker permit independently of submitting IPC. Optional
  policy adds128MiB to both actual manager memory and host admission. The source
  supervisor durably acknowledges its capture hold before effects; direct Resume
  and manager agent dispatch refuse held sources. Normal manager shutdown waits
  for capture I/O, while the source supervisor independently enforces expiry.
  Production capture has no guest marker mutation. Exact retries, changed-source
  conflict, atomic Pending inspection and source-fenced collection are implemented.
- A positively settled failure can release its producer liveness fence only after
  its I/O has finished under the original exclusive lease. Original VMM and source
  root absence remain mandatory. Actual filesystem tests cover owned session
  lifetime, Pending status, live-source refusal, settled failure GC, and foreign
  output preservation after partial publication. Interrupted unacknowledged work
  retains the stronger original-producer absence requirement.
- Full [Windows checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-managed-checkpoint-validation-windows-bounded.json)
  pass290 tests, and [GNU-root checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-managed-checkpoint-validation-linux-bounded.json)
  pass397 executions, with formatting/strict workspace all-target clippy and340
  identical source inputs. [Musl checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-managed-checkpoint-validation-musl-bounded.json)
  pass21 scoped tests, strict all-target clippy and all4 static guest releases
  on the same340 inputs. All3 successful local check images and the3 failed
  tags are observed absent; useful caches and original evidence remain. The
  [implementation summary](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-managed-checkpoint-implementation-summary.json)
  records exact report hashes and collection proof. The [upstream review and original
  failures](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-managed-checkpoint-upstream-review.json) retain compile/lint
  corrections and two old30-second writer-cut timeouts under full parallelism.
  Workspace tests now use two threads with every ordinary test selected and the
  same cut deadline; actual child stage/wait-channel diagnostics replace discarded
  output. A contention diagnosis remains an inference. No production fence or
  assertion is relaxed. The separate managed KVM gate retains capture60 and adds
  client-disconnect, hold/retry/conflict, actual manager death/reconnect and GC.
  The original9f260a6 run fails after39 groups/380 inputs with Complete collection;
  its exact bytes remain in the [archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-managed-checkpoint-46043276070-archive.json).
  Fresh-target restore, public snapshots, templates, combined M4 and complete
  M5-M6 remain required.

## Active objective

The [manager policy-denial correction](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-manager-denial-upstream-diagnosis.json)
rejects known intent before effects without changing a healthy source journal.
Genuine runtime errors/timeouts still poison Unknown, which Status cannot clear,
and original errors survive collection. A real root IPC test covers both paths
with an unbooted synthetic runtime; physical KVM preservation, exact retry,
manager death/reconnect and GC remain required. The first new fixture failed the
existing Unix socket length guard and now uses a shorter temporary prefix. Its
Failed report remains unchanged. This correction uses its own frozen340-source
export; the separate private continuation loader is outside this correction's
compiled input and acceptance. Final [Windows checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-manager-denial-validation-windows-final.json)
pass290 tests and [GNU-root checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-manager-denial-validation-linux-final.json)
pass398, both with formatting and strict workspace all-target clippy.
[Musl checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-manager-denial-validation-musl-final.json) pass21 scoped
tests, strict firecracker/init all-target clippy and all4 static guest releases.
All three reports bind identical340 inputs. The exact owned source export and
both successful check images are collected with positively observed absence;
the failed tags are also absent. Useful caches, raw failures and check evidence
remain. See the [corrective summary](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-manager-denial-implementation-summary.json).
The [follow-up raw archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-managed-checkpoint-46051406682-archive.json)
retains the Failed/Unknown46051406682 result at26d845e. All three new managed
capture/hold/reconnect groups pass. Source removal at
firecracker_managed_checkpoint_contract.py:101 returns unconfirmed; a later
physical observation finds that source VMM/supervisor/root/cgroups absent. That
does not establish complete cleanup of the whole run. The internal error is
redacted, so the precise exit/collection cause still requires diagnosis. CI at
the same commit passes both platforms. A fresh complete managed64 gate remains
required before accepting this source.

The next [private continuation](native-continuation.md) implements a durable
single-use target claim, same-observer source absence, extra mutable-drive quota
and referenced-object GC fences. A fresh unconfigured jailed VMM loads paused
from independent drive/state/memory copies; immutable memory backing, frozen
protocol3 authority transfer and explicit thaw precede workload admission.
The private probe requires the original captured execution UUID and retained RAM
token without a Start replay, old-generation refusal, exact target collection,
unchanged checkpoint objects and no relaunch after exact retry. Native persistent
manager/supervisor restoration and public integration remain required. Current
Windows290/GNU-root400 full checks and musl21 scoped tests/strict clippy/static4
releases pass on342 identical inputs. All3 owned successful check images are
collected with observed absence; useful caches and original failures remain in
the [local summary](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-continuation-implementation-summary.json).
The new actual continuation gate remains required after the separately observed
managed-source collection failure is resolved. The
[upstream review](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-continuation-upstream-review.json) pins Firecracker,
its Go SDK and OpenSandbox sources and records their applicability limits.

Implement the complete M0-M6 design in the dedicated mark0-cn/GoldenHoop repository and push staged, verified commits.

The current capture/store increment adds actual owned-Machine snapshot dispatch,
source-independent durable publication, per-capture intent/object receipts and
shared disk reservations. Targeted GNU-root4 tests pass; final339-source Windows290
and Linux-root394 workspace checks pass, including formatting and strict all-target
clippy. Musl21 scoped tests, strict clippy and all4 static guest release builds
pass on identical339 inputs. All3 successful local images and both failed tags
are observed absent, with useful caches and original failures retained. See the
[implementation summary](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-checkpoint-capture-implementation-summary.json).
Its real KVM capture workflow is accepted at47ac2cc above. New native-manager
integration has its own local and hardware gates. The current private continuation
adds its separate claim/loader and still needs actual target evidence. Native
persistent manager restoration and public integration remain unimplemented.

The preceding6c32d1a private checkpoint-content increment adds a pinned versioned manifest,
exact runtime and reserved-byte admission, and independently verified read-only
anonymous state/memory/disk copies. After correcting private boot identity below,
final formatting, strict all-target workspace clippy and full tests pass Windows290
and Linux-root390 executions, including an isolated filesystem child. The same335
inputs also pass musl21 descriptor/control/init tests, strict clippy and all4
static guest release builds. All3 owned check images are collected with positive
absence, preserving useful caches and all original evidence. See the
[implementation summary](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-checkpoint-content-implementation-summary.json).
It is not an implemented snapshot capture, durable
store, shared reservation, source-absence proof or restore. See
[content admission](native-checkpoint-content.md). The preceding protocol3
source b18bd35 passes CI46019278574, but its same-VMM gate46019365079 fails
before completed groups: the private boot probe omitted the generation/task
arguments now required by protocol3. Its real guest kernel boot is observed,
agent readiness is refused, and collection is Complete. The correction supplies
those arguments and confirms control identity for every native boot; the retained
harness also checks the actual kernel command line. Original367-input failure
bytes are retained in the [archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-guest-authority-46019365079-archive.json)
and [diagnosis](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-guest-authority-probe-generation-diagnosis.json).
The corrected6c32d1a source now passes its own55/371/Complete gate above; it does
not inherit acceptance from source376 or portable checks.

## Current stage

Protocol3 binds every native workload frame to its current generation at the
guest effect admission guard. A frozen transition records exact source/target,
barrier and restoration intent without opening workloads; old or delayed frames
cannot gain target authority after thaw. The host method also authenticates the
physical target VMM and requires a confirmed frozen response. A durable single-use
host claim, actual fresh-VMM restore and public snapshot integration remain
unimplemented. Private capture/store is accepted at47ac2cc; new manager code has
its own pending gates above.
Historical b18bd35 Windows287/Linux-root383 formatting, strict all-target clippy and
workspace tests pass with331 exact inputs after updating the transport fixture
for generation scope and physical-target no-dispatch. Final musl21
(descriptor3/control-wire5/init13), strict all-target clippy and four static
release binaries also pass on those same331 inputs. All four successful local
check images are removed and positively observed absent; useful caches and all
original pass/fail evidence are retained. See the
[implementation summary](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-guest-authority-implementation-summary.json). The first same-VMM gate at b18bd35 fails in the preceding private probe;
authority transition cases were not reached. Corrected6c32d1a passes the actual
authority55 gate; the new full-capture gate remains required. See
[guest authority](native-authority.md). This does not accept a memory restore.

The preceding source376328c is independently accepted:

- Public selected-image [run46009592844](https://github.com/mark0-cn/GoldenHoop/actions/runs/46009592844) passes53 actual groups with366 verified inputs and Complete collection. Two real runsc-prepared disks have distinct guest markers and VM identities; original source blobs are collected, live disks remain usable, and same running/paused VMs recover after actual worker/manager SIGKILL without spare probe capacity. [Summary](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-image-placement-acceptance-summary.json).
- Private protocol2 [run46009598894](https://github.com/mark0-cn/GoldenHoop/actions/runs/46009598894) passes52 actual groups with365 verified inputs and Complete collection. The counter stops changing on the physical disk, new effects refuse, PID1 remains reachable and the original command resumes after thaw; concurrent write was actually refused with its disk path absent. [Summary](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-guest-barrier-acceptance-summary.json).

The accepted source376328c protocol2 closes and drains workload request admission,
observes the actual agent/workload freezer and syncs the root filesystem before
acknowledging quiescence. PID1/control and agent/workloads share an aggregate task
ceiling through separate children. A dispatched agent effect without a complete
reply permanently fences future capture for that guest; source thaw does not
pretend to reconcile it. At that source, the boot generation still owns guest authority;
protocol3 above adds only the guest transition primitive. Final formatting,
strict all-target workspace clippy and all tests pass Windows285/Linux-root377.
All 331 source inputs match the separate musl descriptor3/control-wire3/init10
tests, strict musl clippy and four static guest release binaries. All four local
successful check images are removed and positively observed absent, with useful
caches and evidence retained. See [quiescence](native-quiescence.md) and the
[implementation summary](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-guest-barrier-implementation-summary.json).

The initial native placement run46002623045 at c4b8d87 failed during static guest
compilation, with zero runtime cases. Windows/Ubuntu CI46002592091 passes on that
source, but does not accept placement. The correction uses target-aware libc
ancillary lengths and filesystem integer normalization, following a pinned nix
comparison. Ubuntu CI now exercises the musl guest ABI too. The failed broad
musl-host root test remains Failed: this Rust implementation lacks metadata
birthtime there, so native host receipts refuse it. GNU/Linux host root tests
remain unchanged; the static musl guest check has an explicit distinct scope.
See the [original failure and diagnosis](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-image-input-musl-diagnosis.json).
Both independent real workflows now accept corrected source376328c. The original
failure remains unchanged, and no skipped or synthetic test substitutes for KVM.

The public native prepared-image increment resolves immutable Ready references,
hands an anonymous verified descriptor through the authenticated manager, and
copies it into the acknowledged VM-owned jail. Per-generation journals retain
the selected manifest, and recovery no longer depends on source jobs or blobs.
Administrator policy pins the builder inventory and bounds tmpfs staging and
combined fixed/selected disk reservations. Same-context completed probe receipts
can support quota-only restart validation only with a freshly authenticated live
VM. The dedicated public two-image workflow retains root47 and adds actual
conversion, admission, block-release, blob collection and running/paused recovery
checks. The first gate failed before VM launch; corrected source376328c now
passes actual placement53/366/Complete. Subsequent protocol3 changes retain their
own unverified runtime scope.
See [native images](native-images.md) and the
[implementation evidence](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-image-input-implementation-summary.json).

Same-boot/exact-configuration native-manager recovery is accepted at ef8c360: Windows281/Linux-root348 full checks and all 32 actual KVM groups pass, including three real manager SIGKILLs, same-VM command continuation, paused recovery and expiry with worker/manager dead. The hardware report binds 342 source inputs and confirms Complete collection. The first fixture failure remains Failed/Unknown. Earlier unacknowledged metadata/allocation, snapshots, restore, templates, combined M4 and all M5-M6 remain active.

Same-boot interrupted-metadata recovery is accepted at d45128f: inode-bound receipts, complete initial claims and independent per-target reconciliation pass Windows281/Linux-root351 full checks, seven targeted filesystem/process checks and all 37 actual release/KVM groups with Complete collection. Earlier unacknowledged allocation effects and complete M4-M6 remain open.

Same-boot acknowledged generation-cgroup fencing is accepted at 75bda2b: Windows281/Linux-root353 full checks and all 41 actual cgroup/metadata/KVM groups pass with Complete collection. VM-root inode/partial-collection recovery and the remaining M4-M6 scope remain active.

The latest private image increment adds actual local producer fences and same-generation source/disk recovery at 03c54eb. Windows281/Linux-root345 checks, actual source7/preparation9/local-crash8 groups and eight actual default-runsc crash groups pass with Complete collection. Combined M4 acceptance and the full remaining M0-M6 scope are retained below.

M0-M3 are accepted on the tested Linux runc-development/gVisor and retained S3-compatible configurations. M3 Stage45839996451 passes all seven jobs and 63 source-verified reports with Complete collection. M4 is active: the basic native KVM/private/public lifecycle passes 23 groups, now extended to 32 with accepted same-boot manager recovery at ef8c360. At 0060f4b, the private source-to-disk pipeline passes seven actual default-runsc groups, and produced-disk KVM consumption passes 14 groups, with Complete conversion/guest resource collection and 317/321 verified inputs. Auxiliary trace collection retains a separate historical Unknown result; its filename correction is independently replay-tested and awaits combined-stage acceptance. Earlier interrupted allocation/abandoned metadata, public image placement, disk/volume/memory snapshots, restore authority, templates and combined M4 Stage acceptance remain open. The complete M5 Kubernetes/operator/PostgreSQL/placement/pool/batch/volume and M6 installation/upgrade/benchmark/release objectives are unchanged.

## Implementation and validation log

The private Ready-image consumption bridge is accepted at a4587f9.
It adds canonical job/generation/manifest references, administrator-pinned
inventory checks, actual provider-absence checks and a locked, verified
anonymous disk copy. The library hands an owned descriptor to its host consumer;
the administrator CLI can inspect metadata or exercise and close the copy.
Windows283/Linux-root363 formatting, strict clippy and full workspace tests pass
with 326 identical frozen inputs. Both actual anonymous-file tests cover verified
bytes, source collection, descriptor closure, corrupt partial-copy refusal and
untrusted staging refusal. Metadata-only admission tests are synthetic; they do
not accept a converter or VM. The independent canonical manifest vector also
passes both tests with `serde_json/preserve_order` enabled. See the
[implementation summary](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-ready-materialization-implementation-summary.json).
The failed intermediate full check remains Failed: its immediate root-lock
reacquisition assertion failed during parallel process tests. The unchanged
assertions now execute in an exact isolated child process; production locking
is unchanged, and the original transient holder was not traced. Both owned
local check images are removed and their absence is recorded. Source-bound
CI45989941212 passes on Windows and Ubuntu. Actual default-runsc
[run45990105658](https://github.com/mark0-cn/GoldenHoop/actions/runs/45990105658)
passes ten groups and verifies 329 inputs with Complete collection, including
67108864 anonymous materialized bytes and actual descriptor closure. Its trace
artifact is a separate zero-group diagnostic. See the
[acceptance summary](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-ready-materialization-pipeline-acceptance-summary.json).
The newer native selected-image implementation above remains subject to its
public/KVM gate; snapshots/restore/templates and M5-M6 remain open.

The native prepared-image increment passes final formatting, strict all-target
workspace clippy and all workspace tests on Windows283/Linux-root370 with 330
identical frozen source inputs. Actual Linux descriptor tests exercise SCM_RIGHTS,
CLOEXEC and excess/truncated-rights closure; a kernel-lock test exercises parallel
Ready readers and exclusive producer/collector exclusion. Policy/journal tests
are synthetic. Earlier compile/lint failures and pre-final successful checks
remain unchanged historical evidence. All five successful local check images
have been scoped, removed and positively observed absent; useful caches and all
evidence are retained. Python harness AST checks pass. The dedicated real
public/KVM placement report is still required before this increment is accepted.

M0 is implemented and pushed in commit 94cb4e75f07e6df447d9beca6b0453a0e6014012: independent repository, domain contracts, state/capability invariants, driver boundary, schema export and CI definition.

- cargo test --workspace: 13 integration tests passed (8 orchestration invariants, 5 wire-contract tests).
- cargo fmt --all --check: passed.
- cargo clippy --workspace --all-targets -- -D warnings: passed.
- Developer environment: Windows Rust 1.99.1; Linux Docker Desktop 29.9.2; gVisor absent; KVM not exposed by the Docker Desktop WSL host.
- GitHub CI: Ubuntu and Windows passed in [run 45316934899](https://github.com/mark0-cn/GoldenHoop/actions/runs/45316934899).

M1 is implemented and verified at 1324f0c; its increments and evidence follow. The Rust sandbox agent supports a private Unix RPC bridge, literal commands, execution events, binary files, output bounds, cancellation and timeout descendant collection. Normal commands run sequentially as UID 1000 with zero effective capabilities. File operations are constrained by directory capabilities.

- Windows Rust 1.99.1: formatting, clippy with warnings denied, and 14 tests passed.
- Linux Rust 1.100.0 inside the image build: formatting, clippy with warnings denied, and 15 tests passed.
- The actual Docker/runc agent contract passed all 10 cases on Docker Desktop. [Evidence](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m1-agent-runc-windows-docker.json) records source hashes, runtime versions, individual results and confirmed container cleanup.
- The agent increment is pushed in commit 65c559aa57756a447c9a5d391e097bb2e993ab77. [CI run 45319722824](https://github.com/mark0-cn/GoldenHoop/actions/runs/45319722824) passed on Windows and Ubuntu.
- Both runc and actual gVisor agent suites passed all 10 cases with confirmed cleanup in [run 45319722773](https://github.com/mark0-cn/GoldenHoop/actions/runs/45319722773). [Raw CI evidence](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45319722773/agent-runsc/agent-runsc.json) records runsc release-20261116.0. The local host still has no runsc runtime.
- The Docker driver now provisions a trusted static musl agent into independent Linux workload images, validates ownership and create retries, reconnects through runtime labels, pauses/resumes and confirms removal. A separate Rust expiration worker scans absolute deadlines outside the workload.
- The local actual driver contract passed 14 cases, including a fixture with a conflicting entrypoint, environment and image health check. Image health checks are explicitly disabled so they cannot execute as supervisor root. [Driver evidence](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m1-driver-runc-windows-docker.json) includes source hashes and image identities. All created containers and bundle volumes were removed, and the fixture image was deleted after validation.
- The static agent also passed all 10 actual local cases. [Static-agent evidence](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m1-agent-static-runc-windows-docker.json). The expanded CI matrix will exercise the static agent and Rust driver on gVisor before that driver profile is counted as verified.
- The expanded matrix has now passed: [run 45321663501](https://github.com/mark0-cn/GoldenHoop/actions/runs/45321663501) verified both runc and gVisor with 10 agent cases and 14 driver cases each, including cleanup of test containers, bundle volumes and the fixture image. [Raw gVisor driver evidence](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45321663501/agent-runsc/driver-runsc.json). [Windows/Ubuntu CI 45321663515](https://github.com/mark0-cn/GoldenHoop/actions/runs/45321663515) also passed for Docker increment 83d4aa1ef1099f5fd5d31185b517c2dc2c5f14b7.
- A SQLx/SQLite store now persists installation identity, desired/observed lifecycle, operations, idempotency, cancellation, execution results and event cursors. Seven durability/race tests pass locally, in addition to the existing domain/agent tests. They include real database close/reopen and confirmed removal of the temporary database directory. [Persistence design](store.md).
- Persistence commit e1c27d23daac141080610fcd983c3b9ea3b69284 passed [Windows/Ubuntu CI 45324136552](https://github.com/mark0-cn/GoldenHoop/actions/runs/45324136552). In [runtime run 45324136353](https://github.com/mark0-cn/GoldenHoop/actions/runs/45324136353), both agent suites and the runc driver suite passed, while the gVisor driver returned a backend error. Both cleanup gates passed. Its cause is still unknown; [the failed-step log](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45324136353/failed-step.json) is retained with its raw-content hash, and contract phase/backend diagnostics are being added before the next run. This run is not counted as a gVisor driver pass.
- Diagnostics in [run 45326463769](https://github.com/mark0-cn/GoldenHoop/actions/runs/45326463769) reproduced a gVisor paused-expiry deletion failure: Docker returned HTTP 500 because the runtime PID was a zombie. Final cleanup on a subsequent attempt succeeded. [Diagnostic log](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45326463769/failed-step.json). Deletion now serializes requests per sandbox, uses canonical IDs, retries bounded transient responses and still requires confirmed absence.
- The removal fix fd3ea86f8acee85b4677d0e2677364e45f34aa63 passed [runtime CI 45327770966](https://github.com/mark0-cn/GoldenHoop/actions/runs/45327770966) and [Windows/Ubuntu CI 45327770885](https://github.com/mark0-cn/GoldenHoop/actions/runs/45327770885). The same zombie error actually occurred, the retry executed, and all agent/driver/cleanup gates passed. [Retry observation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45327770966/removal-retry.json), [gVisor result](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45327770966/agent-runsc/driver-runsc.json).
- Independent Rust API and worker services now implement authenticated lifecycle, commands, binary files, operation polling, resumable durable SSE, recovery, expiration and cancellation escalation. Twenty-four Windows domain/agent/store/HTTP tests and the 9-case actual API/worker contract passed. [API evidence](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m1-api-runc-windows-docker.json) includes binary/source hashes, real worker crashes and API downtime. Current-run containers, volumes, processes and temporary directories were removed.
- An earlier API harness run exposed a Windows SQLite connection-close bug during temporary-directory cleanup. It is fixed and later runs verify complete cleanup. Automatic approval rejected removal of that older run's four remaining files with only `blocked by policy`; they remain in the task work directory goldenhoop-api-p94rl206. [Failure and remaining-file record](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m1-api-cleanup-failure-windows.json). No test containers, volumes or service processes remain from that run.
- At the API-only increment, a complete M1 release was not claimed: Rust/Python SDKs, client CLI and gVisor API evidence were still required. Those M1 gaps are now verified below. Firecracker/KVM and Kubernetes remain unverified and unimplemented.
- API/worker commit 9b89bc2 passed [Windows/Ubuntu CI 45329897846](https://github.com/mark0-cn/GoldenHoop/actions/runs/45329897846). [Runtime CI 45329897830](https://github.com/mark0-cn/GoldenHoop/actions/runs/45329897830) passed the runc API suite; gVisor passed its agent/driver suites and first seven API cases, then failed the PID-pressure cancellation assertion. [The failing API record](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45329897830/agent-runsc/api-runsc.json) confirms resource and temporary-file cleanup, but lacks the terminal state and cannot establish a cause. The next run captures pre-cancel Docker state/stats, execution/sandbox results and runtime OOM/exit observations, and gives this stress case the default 1 GiB memory budget to separate pressure sources. It retains the cancelled-result assertion. This failed run is not counted as a complete gVisor API pass.
- In [runtime CI 45331678863](https://github.com/mark0-cn/GoldenHoop/actions/runs/45331678863), runc passed again; gVisor's pressure container was already absent before the cancellation request. [Evidence](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45331678863/agent-runsc/api-runsc.json) confirms cleanup, but this test-side inspect race hid the durable terminal record. The pressure test now records Docker exit/kill/OOM/removal events and the durable records even if the container is gone. It distinguishes command cancellation from an observed runtime failure: the latter requires a failed result, a recorded runtime exit, an actual Docker die event and confirmed cleanup. This is containment of a runtime failure, not a successful cancellation or a proven OOM. Normal cancellation remains a separate required case.
- [Runtime CI 45333147552](https://github.com/mark0-cn/GoldenHoop/actions/runs/45333147552) passed both profiles: 10 agent, 14 driver and 9 API cases each, with resource/temporary-directory cleanup confirmed. The gVisor pressure case actually observed runtime exit code 2 and Docker `OOMKilled=false`, then a failed execution and Docker die/destroy events. [Raw record](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45333147552/agent-runsc/api-runsc.json). This establishes reported failure and containment under pressure; it does not establish the internal cause of runsc's exit or successful cancellation of that crashed runtime.
- The Rust SDK, Rust CLI and Python sync/async SDK now support lifecycle, operations, commands, cancellation, binary files, bounded resumable SSE and explicit lease cleanup. All 29 Windows Rust tests and seven Python protocol regressions pass, including EOF-without-completion refusal. The [combined local API/client run](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m1-client-runc-windows-docker.json) passed all 10 cases and all four clients, including exception/cancellation cleanup. Resource/process/temporary-directory cleanup was confirmed. [Client usage and semantics](clients.md).
- Client commit 1324f0cfce6a7e2f80322e144c030cafa0bbb06e passed [Windows/Ubuntu CI 45333909471](https://github.com/mark0-cn/GoldenHoop/actions/runs/45333909471) and [complete runtime CI 45333909489](https://github.com/mark0-cn/GoldenHoop/actions/runs/45333909489). Both actual runc and gVisor ran all 10 API/client cases, all four clients and the agent/driver contracts, with cleanup confirmed. [Raw gVisor client evidence](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45333909489/agent-runsc/api-runsc.json). M1's defined gates are satisfied; this is not M2-M6 or v1.0 completion.

M2 is in progress. The first increment adds actual runtime diagnostics through the worker, SDKs and CLI. Startup probes only advertise Diagnostics after an actual cgroup sample. Missing counters, paused sampling, unavailable workers and runtime absence remain distinct.

- Formatting, warnings-denied clippy and all 29 Windows Rust tests passed. The [11-case local API/client suite](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-diagnostics-runc-windows-docker.json) passed, including a touched 32-MiB allocation, increased CPU/memory samples, paused null usage, worker-outage refusal and confirmed absence after deletion. The [15-case local driver contract](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-driver-diagnostics-runc-windows-docker.json) also passed, including actual metrics and cross-installation ownership refusal. All current-run containers, volumes, processes and temporary files were removed. Actual gVisor diagnostics remain a separate gate.
- Diagnostics commit f491226 passed [Windows/Ubuntu CI 45335069217](https://github.com/mark0-cn/GoldenHoop/actions/runs/45335069217) and [runc/gVisor CI 45335069309](https://github.com/mark0-cn/GoldenHoop/actions/runs/45335069309). Both runtimes passed all 11 API/client cases and the expanded 15-case driver suite. [Raw gVisor samples](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45335069309/agent-runsc/api-runsc.json) include actual memory/CPU growth, paused null usage and confirmed runtime absence. Cleanup passed throughout.
- The artifact storage layer now supports private local roots and explicit S3-compatible backends, conditional immutable writes, bounded integrity-checked reads and confirmed deletion. All 34 Windows Rust tests pass. Five storage regressions cover actual local files and HTTP protocol faults; the [actual 9-case S3-compatible contract](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-artifact-s3-windows-docker.json) passed against pinned RustFS 1.0.6. The test bucket was empty/deleted, and its container, temporary resources and downloaded image were removed. AWS S3 itself and the new Linux/S3 CI job remain unverified. Public artifact routes, durable artifact tasks and Artifacts capability advertisement are not implemented yet; [the integration contract](artifacts.md) records that remaining work.
- Storage commit 0d1a39e passed [Windows/Ubuntu CI 45337036435](https://github.com/mark0-cn/GoldenHoop/actions/runs/45337036435), [runc/gVisor regression CI 45337036498](https://github.com/mark0-cn/GoldenHoop/actions/runs/45337036498) and [actual S3-compatible Linux CI 45337036525](https://github.com/mark0-cn/GoldenHoop/actions/runs/45337036525). [Linux S3 evidence](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45337036525/artifact-s3/artifact-s3.json) confirms all nine cases, an empty/deleted test bucket, fixture cleanup and image removal. AWS S3 itself remains unverified.
- The next metadata increment adds domain DTOs, immutable prepared artifact content, idempotent operations, retained-artifact quotas, atomic publication/deletion and transactional schema-1-to-2 migration. All 38 Windows Rust tests pass, including four new durability tests covering real database reopen, preserved legacy IDs/operations, deletion/upload races, resurrection refusal and cleanup-dependent quota release. Test database directories were closed and removed. Worker capture/public API integration and capability advertisement remain pending.
- The metadata increment also passed the [11-case actual API/client regression](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-artifact-state-runc-windows-docker.json) with schema 2. This verifies the existing lifecycle/restart/command/diagnostic clients still work after migration; it is not a public artifact API pass. All test containers, volumes, service processes and temporary files were removed.
- Metadata commit 8021436 passed [Windows/Ubuntu CI 45338964385](https://github.com/mark0-cn/GoldenHoop/actions/runs/45338964385), [runc/gVisor CI 45338964383](https://github.com/mark0-cn/GoldenHoop/actions/runs/45338964383) and [actual S3-compatible CI 45338964337](https://github.com/mark0-cn/GoldenHoop/actions/runs/45338964337). [Raw gVisor regression](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45338964383/agent-runsc/api-runsc.json) and [S3 record](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45338964337/artifact-s3/artifact-s3.json) retain actual results and cleanup observations.
- The public artifact increment now implements authenticated capture/list/get/download/delete, durable worker reconciliation, local/S3 configuration, namespace binding, conditional capability advertisement and Rust/Python/CLI methods. All 39 Windows Rust tests, eight Python protocol regressions, formatting and warnings-denied clippy pass. The [12-case local API/client suite](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-artifact-api-runc-windows-docker.json) passes with all four clients, source expiry, service restarts, idempotent replay and confirmed deletion. This increment's expanded Linux/gVisor CI is still pending.
- The [15-case S3-compatible API/client suite](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-artifact-api-s3-runc-windows-docker.json) also passes against pinned RustFS 1.0.6. Actual backend pause and worker kill exercise prepared-metadata recovery: changed source is refused, and an explicitly injected already-committed original blob is recovered without changing identity/digest. An explicitly injected late write after confirmed deletion is collected by the worker without republishing. These fixture injections are labeled in the evidence. They do not establish AWS S3 compatibility.
- Current artifact tests verify no backend objects remain, delete the fixture bucket, remove all created containers/volumes/service processes/temp directories and remove the downloaded RustFS image. Scoped host checks confirm no GoldenHoop test resources remain. Useful source images and build caches are retained. The previously policy-blocked four-file cleanup exception remains as recorded above.
- Public artifact commit fa5afc8 passed [Windows/Ubuntu CI 45345545428](https://github.com/mark0-cn/GoldenHoop/actions/runs/45345545428), [runc/gVisor CI 45345545430](https://github.com/mark0-cn/GoldenHoop/actions/runs/45345545430) and [S3-compatible CI 45345545442](https://github.com/mark0-cn/GoldenHoop/actions/runs/45345545442). Both actual runtimes passed 12 API/client, 15 driver and 10 agent cases; [raw gVisor result](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45345545430/agent-runsc/api-runsc.json). Linux S3 passed the nine blob cases plus the [15-case full API/client and recovery suite](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45345545442/api-s3/api-s3.json), with fixture bucket/container/volume/image and temporary-directory cleanup confirmed. AWS S3 itself remains unverified.
- The private agent session increment implements persistent stdin pipes and actual PTYs, controlling-terminal setup, binary writes, resize, stdin close for pipes, ordered replay-safe control receipts and refusal to resend uncertain partial input. Commands and sessions share the existing execution/cleanup boundary. All 40 Windows Rust tests and 42 Linux Rust tests pass with formatting and warnings-denied clippy. The static musl agent builds successfully. The [14-case actual local agent suite](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-session-agent-runc-windows-docker.json) passes, including retained variables/cwd, a queued normal command, real tty identity, resize/SIGWINCH, binary input, uncertain write refusal and escaped-descendant cancellation. Its container was removed. Expanded gVisor CI, durable session controls, public routes, clients and capability advertisement remain pending. [Session contract](sessions.md).
- Agent session commit 34476bd passed [Windows/Ubuntu CI 45347370633](https://github.com/mark0-cn/GoldenHoop/actions/runs/45347370633), [runc/gVisor CI 45347370569](https://github.com/mark0-cn/GoldenHoop/actions/runs/45347370569) and [S3-compatible CI 45347370558](https://github.com/mark0-cn/GoldenHoop/actions/runs/45347370558). Both actual runtimes pass all 14 agent cases, 15 driver cases and 12 API/client regressions. [Raw gVisor session transport result](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45347370569/agent-runsc/agent-runsc.json). The [15-case S3 API/client regression](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45347370558/api-s3/api-s3.json) also passes with confirmed cleanup. This verifies the private agent transport, not public session integration.
- Schema 3 now persists session specifications and ordered input controls with immutable settled receipts, shared execution quotas, separate create-key scopes and atomic terminal/Unknown-input publication. All 43 Windows Rust tests pass with formatting and warnings-denied clippy, including three session durability tests covering concurrent replay, conflict/gap refusal, budget rollback, actual SQLite reopen and migration from a schema-2 fixture retaining prior resources. The existing schema-1 migration test also passes through the upgrade chain. Worker/public session integration and the expanded schema-3 Linux/runtime CI remain pending.
- The metadata increment passed the [12-case actual API/client regression with schema 3](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-session-state-runc-windows-docker.json). It confirms the existing command/file/diagnostic/artifact and four-client behavior still works; it is not a public session API pass. All test containers, volumes, service processes and temporary directories were removed.
- Session metadata commit 35a4517 passed [Windows/Ubuntu CI 45348670865](https://github.com/mark0-cn/GoldenHoop/actions/runs/45348670865), [runc/gVisor CI 45348670889](https://github.com/mark0-cn/GoldenHoop/actions/runs/45348670889) and [S3-compatible CI 45348670875](https://github.com/mark0-cn/GoldenHoop/actions/runs/45348670875). The [gVisor API regression](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45348670889/agent-runsc/api-runsc.json) and [S3 API regression](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45348670875/api-s3/api-s3.json) pass with confirmed cleanup. Public session integration remained the next increment at that commit.
- The current public session increment adds REST session/control/history/cancellation, a bounded authenticated duplex WebSocket, driver capability probes, worker receipt recovery and the Rust session/socket SDK. All 45 Windows and 47 Linux Rust tests, formatting and warnings-denied clippy pass. Two socket regressions refuse EOF without completion and wrong IDs/sequence gaps. The [16-case local API/client suite](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-session-api-runc-windows-docker.json) passes, including actual API/worker restart with retained shell state, public PTY binary input/resize, lost-runtime queued input becoming Unknown, paused interactive expiry without the API, and Rust SDK WebSocket reconnect/replay without duplicated input. All current-run resources and temporary directories were removed. S3 regression and expanded public-session CI remain pending; Python/CLI session bindings, code contexts and isolated sessions are still incomplete.
- The expanded [19-case actual S3-compatible API/client suite](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-session-api-s3-runc-windows-docker.json) also passes with public sessions and the Rust WebSocket client. Prepared-blob recovery, changed-source refusal and late-write collection still pass. Its test bucket is empty/deleted; test containers/volumes/processes/temp directories and the downloaded RustFS image are removed. The earlier [harness-only failure](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-session-api-harness-failure-windows.json) used an incorrect sandbox-ID accessor, was corrected before the passing runs, and also confirmed cleanup. This increment's Linux/gVisor/S3 CI remains pending.
- Public session commit 5971cda passed [Windows/Ubuntu CI 45352264645](https://github.com/mark0-cn/GoldenHoop/actions/runs/45352264645), [runc/gVisor CI 45352264732](https://github.com/mark0-cn/GoldenHoop/actions/runs/45352264732) and [S3-compatible CI 45352264556](https://github.com/mark0-cn/GoldenHoop/actions/runs/45352264556). Both actual runtimes passed 16 API/client, 15 driver and 14 agent cases, including public sessions and the Rust WebSocket client. [Raw gVisor result](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45352264732/agent-runsc/api-runsc.json). The [19-case S3 API/client regression](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45352264556/api-s3/api-s3.json) passes with bucket/container/volume/image/temp cleanup confirmed.
- The client increment adds Python sync/native-async session models, control receipts, recovery IDs and bounded wait/cancellation handling, plus Rust CLI session creation/control/receipt/JSON event streaming. All 45 Windows Rust tests and ten Python regressions pass with formatting and warnings-denied clippy. The [16-case actual local API/client suite](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-session-clients-runc-windows-docker.json) passes all four clients with actual pipe shells and PTYs, retained state, replay without duplicate input, binary input, resize, SSE resume/completion and cleanup. Its temporary files, containers, volumes and processes were removed. The expanded client Linux/gVisor/S3 CI remains pending. Python and CLI use REST/SSE; Rust additionally exposes the native WebSocket wrapper. Code contexts and isolated sessions remain incomplete.
- Session client commit c9553e9 passed [Windows/Ubuntu CI 45355405834](https://github.com/mark0-cn/GoldenHoop/actions/runs/45355405834), [runc/gVisor CI 45355405895](https://github.com/mark0-cn/GoldenHoop/actions/runs/45355405895) and [S3-compatible CI 45355405737](https://github.com/mark0-cn/GoldenHoop/actions/runs/45355405737). Both actual runtimes pass all 16 API/client cases with all four clients, 14 agent cases and 15 driver cases. [Raw gVisor client evidence](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45355405895/agent-runsc/api-runsc.json). The [19-case S3 API/client suite](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45355405737/api-s3/api-s3.json) also passes, with resource, fixture-image and temporary-directory cleanup confirmed. Shell/PTY, diagnostics and retained artifacts are verified M2 groups; code contexts and isolated sessions remain incomplete.
- The code-context foundation adds a portable Rust Jupyter wire codec using HMAC-SHA256, original-frame verification before JSON parsing, bounded frame/JSON/message sizes and zeroized non-Debug key storage. All 48 Windows Rust tests pass with formatting and warnings-denied clippy. Three codec tests include an independent Python-stdlib HMAC vector and make unsigned routing/binary-buffer scope explicit. This establishes a parser/authentication primitive, not kernel interoperability or code-context execution. Kernel transport/lifecycle, clients and capability advertisement remain unimplemented. [Implementation plan and trust boundary](code-contexts.md). The new codec's Linux/runtime/S3 regression CI is pending.

- Jupyter wire commit e81ddbb passed [Windows/Ubuntu CI 45358535146](https://github.com/mark0-cn/GoldenHoop/actions/runs/45358535146), [runc/gVisor CI 45358535245](https://github.com/mark0-cn/GoldenHoop/actions/runs/45358535245) and [S3-compatible CI 45358535254](https://github.com/mark0-cn/GoldenHoop/actions/runs/45358535254). [Raw gVisor client evidence](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45358535245/agent-runsc/api-runsc.json) and [S3 API evidence](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45358535254/api-s3/api-s3.json) retain confirmed cleanup. These regressions did not exercise an actual language kernel.
- The Linux Rust IPC experiment now passes against an actual IPyKernel workload using protocol 5.3. The [local runc evidence](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-kernel-ipc-runc-windows-docker.json) records authenticated readiness, retained state across two snippets, stdout and rich result 42, one expected ValueError, matching reply/output-idle completion, kernel exit 0, private-file removal and container/fixture-image absence. This is two successful snippets and one expected interpreter error, not three successful executions or a public code-context API. Windows formatting, warnings-denied clippy and all 48 Rust tests pass; the Linux fixture build passes its corresponding checks and 50 tests. Actual gVisor kernel IPC is added as a separate CI gate and is pending. Production per-context UID isolation, durable execution, clients and capability advertisement remain incomplete.

- Actual kernel experiment commit cd378d6 passed [Windows/Ubuntu CI 45361159113](https://github.com/mark0-cn/GoldenHoop/actions/runs/45361159113), [runc/gVisor CI 45361158783](https://github.com/mark0-cn/GoldenHoop/actions/runs/45361158783) and [S3-compatible CI 45361159303](https://github.com/mark0-cn/GoldenHoop/actions/runs/45361159303). Both runtimes additionally pass the new actual IPyKernel experiment: [runc](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45361158783/agent-runc/kernel-runc.json), [gVisor](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45361158783/agent-runsc/kernel-runsc.json). Kernel exit/private-file/container/image cleanup is confirmed. Existing agent/driver/API/client/S3 gates also pass. This verifies that experiment, not production code contexts.
- The reusable Linux Jupyter IPC transport now enforces declared data-frame (2 MiB), message (16 MiB/64 frames) and command (16 KiB) bounds before body reservation, validates peer UID/READY role, preserves interrupted receive state and refuses further sends after interrupted/failed delivery. It uses a narrow Rust ZMTP 3.0/NULL implementation over Unix streams with no automatic reconnection/resend, and removes the former zeromq dependency. NULL framing still requires Jupyter JSON HMAC verification. Four new Linux fault regressions pass alongside the full 54-test Linux suite; Windows retains 48 passing tests, formatting and warnings-denied clippy. The [actual bounded-transport runc experiment](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-kernel-bounded-ipc-runc-windows-docker.json) passes with complete private-file/container/fixture-image cleanup. Payload bounds do not promise an exact resident-memory quota. Expanded bounded-transport gVisor CI is pending; production context integration remains incomplete.

- Bounded IPC commit 27e7a07 passed [Windows/Ubuntu CI 45362403818](https://github.com/mark0-cn/GoldenHoop/actions/runs/45362403818), [runc/gVisor CI 45362403663](https://github.com/mark0-cn/GoldenHoop/actions/runs/45362403663) and [S3-compatible CI 45362403648](https://github.com/mark0-cn/GoldenHoop/actions/runs/45362403648). The [actual gVisor kernel record](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45362403663/agent-runsc/kernel-runsc.json) confirms the bounded Rust transport, state/result/error loop and complete cleanup. All pre-existing runtime/client/storage gates also pass.
- The private Rust agent now implements Python code-context creation, bounded per-context queues, stable-ID run memoization, acknowledged event cursors, close/cancel/timeout and actual scoped collection. Four kernel UIDs share workspace GID 1000; uploaded files/directories now permit that shared-group access. A reusable Jupyter conversation layer validates authenticated epoch, parent IDs and channel roles; kernel status remains separate from OS exit. Context close serializes with result publication, and failed cleanup retains its UID slot. The [eight-case actual runc context suite](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-context-agent-runc-windows-docker.json) passes retained state, real stdout/stderr/results/errors, late-output provenance, duplicate-free file writes, concurrent namespaces and normal-command coexistence, setsid descendant/queued-run collection, crash/epoch/oversized-frame refusal, output limits, UID reuse and startup-close races. The fixture image and test container are removed.
- The [minimal-image missing-kernel test](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-context-missing-kernel-runc-windows-docker.json) passes explicit failure/cleanup/no-relaunch without fallback. The [14-case existing agent regression](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-context-agent-regression-runc-windows-docker.json) and [bounded IPC experiment](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-context-kernel-interop-runc-windows-docker.json) also pass. Formatting, warnings-denied clippy, all 50 Windows and 56 Linux Rust tests pass. Initial harness-only failures expected exactly mode 0700; [actual mode observations](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-context-private-mode-observation-windows.json) showed 01700 (sticky bit with no group/other access), and the corrected boundary assertion passes. [Initial failure](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-context-agent-initial-failure-windows.json) and [detailed failure](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-context-agent-private-mode-failure-windows.json) retain confirmed container cleanup. Actual gVisor private-context CI is added and pending. Public durable context operations, driver probes/capability advertisement, SDKs and CLI remain incomplete; no full code-context or M2 release is claimed.

- Private context commit 1c545e9 passed [Windows/Ubuntu CI 45366452412](https://github.com/mark0-cn/GoldenHoop/actions/runs/45366452412), [runc/gVisor CI 45366452173](https://github.com/mark0-cn/GoldenHoop/actions/runs/45366452173) and [S3-compatible CI 45366452178](https://github.com/mark0-cn/GoldenHoop/actions/runs/45366452178). Both actual runtimes pass all eight private-context groups and the missing-kernel case alongside the existing contracts. [Raw gVisor contexts](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45366452173/agent-runsc/contexts-runsc.json), [missing-kernel refusal](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45366452173/agent-runsc/contexts-missing-runsc.json) and [S3 API regression](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45366452178/api-s3/api-s3.json) retain cleanup evidence. This verifies the private agent boundary, not public code-context integration.
- SQLite schema 4 now persists context/run identity and content, open/closed desire, cancellation, dispatch-before-RPC markers, queue/history limits, raw source-event hashes and separate public event cursors. Event application, acknowledgement and result publication commit atomically. Cancel/timeout/Unknown proposals defer completion until collection; close intent wins late kernel results without discarding their diagnostic provenance. Unknown cleanup stays charged and is not published as a final Closed event. Six new file-backed tests pass, including real migration from schema 3 while preserving session/artifact identities, actual close/reopen with ambiguous dispatch, duplicate/gap/identity/output refusal, transaction rollback, queue reservation rollback, deferred cancellation and immutable completion with late output. These tests use synthetic runtime observations.
- Formatting, warnings-denied clippy and all 56 Windows/62 Linux Rust tests pass for this metadata increment. The [16-case actual local API/client regression](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-context-store-api-runc-windows-docker.json) passes under schema 4 with all four clients and existing command/file/session/diagnostic/artifact behavior. Its containers, volumes, processes and temporary directory are removed. New schema-4 Linux/gVisor/S3 CI remains pending. Driver context probes, worker recovery, public context routes and client bindings remain unimplemented; CodeContexts is not advertised. [Durable context semantics](store.md).

- Schema-4 commit 7e47fa2 passed [Windows/Ubuntu CI 45371534898](https://github.com/mark0-cn/GoldenHoop/actions/runs/45371534898), [runc/gVisor CI 45371534885](https://github.com/mark0-cn/GoldenHoop/actions/runs/45371534885) and [S3-compatible CI 45371534876](https://github.com/mark0-cn/GoldenHoop/actions/runs/45371534876). The [gVisor private-context suite](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45371534885/agent-runsc/contexts-runsc.json), existing [API/client suite](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45371534885/agent-runsc/api-runsc.json) and [S3 API suite](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45371534876/api-s3/api-s3.json) pass with cleanup confirmed. Public code-context integration remains pending.
- The Docker driver now has an explicit optional code-context probe and cached profile snapshot. It verifies an actual kernel UID, retained state, non-duplicated run replay, stdout/result 42, an expected kernel error and matching completion/collection events in an owned disposable sandbox. It only adds the native CodeContexts capability after confirmed removal; failed re-probe withdraws it, and mandatory/optional probes serialize. The [five-case actual local driver probe](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-context-driver-probe-runc-windows-docker.json) passes, including missing-image/dependency refusal without fallback. Owned containers and bundle volumes are removed; [fixture cleanup evidence](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-context-driver-fixture-cleanup-windows.json) confirms the separately owned test image is removed. Formatting, warnings-denied clippy, all 56 Windows and 62 Linux Rust tests pass. Actual gVisor optional-probe CI is added and pending. The public worker does not call this gate yet, so its advertised capabilities still exclude CodeContexts.

- Optional driver-probe commit d9f9f0c passed [Windows/Ubuntu CI 45376741652](https://github.com/mark0-cn/GoldenHoop/actions/runs/45376741652) and [S3-compatible CI 45376741593](https://github.com/mark0-cn/GoldenHoop/actions/runs/45376741593). In [runtime CI 45376741607](https://github.com/mark0-cn/GoldenHoop/actions/runs/45376741607), runc passes all five new probe cases, while gVisor passes the first three refusal/baseline cases then reports a kernel-context startup failure. [Raw gVisor failure](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45376741607/agent-runsc/context-probe-runsc.json) confirms cleanup but lacks the native context reason; the cause remains unknown. The failed optional feature is not advertised and is not counted as verified. Probe diagnostics now retain native state, cleanup and startup reason before the next actual gVisor run.
- Diagnostic commit 6c0920f passed [cross-platform CI 45382003447](https://github.com/mark0-cn/GoldenHoop/actions/runs/45382003447) and [S3-compatible CI 45382003510](https://github.com/mark0-cn/GoldenHoop/actions/runs/45382003510). The [actual gVisor probe](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45382003443/agent-runsc/context-probe-runsc.json) identifies initial Unix-socket connection refusal, with the failed context and sandbox collected. A deterministic Linux regression now binds a real Unix socket without listening, observes refusal while its pathname exists, then starts listening and verifies the bounded initial connection succeeds. Initial ENOENT/ECONNREFUSED attempts wait at most two seconds before any protocol bytes; peer validation, handshake failures, established connections and code sends are never retried. Local Linux format/clippy/tests pass through the agent image build. Actual gVisor verification of this startup-race correction is pending; no failure gate is removed.
- Commit c73128c passed [cross-platform CI 45383990935](https://github.com/mark0-cn/GoldenHoop/actions/runs/45383990935) and [S3-compatible CI 45383991043](https://github.com/mark0-cn/GoldenHoop/actions/runs/45383991043). Its [actual gVisor probe](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45383991092/agent-runsc/context-probe-runsc.json) still fails with connection refusal after the bounded initial wait; runc and all cleanup gates pass. The initial-listener regression alone is therefore insufficient to explain this runtime failure. The agent now retains at most 2 KiB of startup stderr and a child exit observation in a bounded startup reason, then discards capture after readiness while continuing to drain. Context collection stops and joins the reader, including failed startup; a Linux regression verifies the memory bound, discard and reader closure. Separate shell/output IPC errors identify the failing channel. Local Windows/Linux format, strict clippy and tests pass. The [eight actual runc private-context groups](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-context-startup-agent-runc-windows-docker.json), [missing-kernel refusal](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-context-startup-missing-runc-windows-docker.json) and [five driver-probe cases](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-context-startup-probe-runc-windows-docker.json) pass with cleanup confirmed; new actual gVisor diagnostics remain pending. No retry of code, relaxed assertion or runtime fallback is introduced.

- Startup-diagnostic commit 9561f51 passed [cross-platform CI 45387144847](https://github.com/mark0-cn/GoldenHoop/actions/runs/45387144847). Its [actual gVisor failure](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45387145016/agent-runsc/context-probe-runsc.json) now identifies kernel SIGABRT and libzmq's empty-interface-list assertion, rather than treating IPC refusal as the cause. The driver removes the redundant NetworkDisabled flag while retaining the standard none network driver; its mandatory probe requires only loopback, a real local exchange and denied IPv4/IPv6 TCP/UDP routes to public, private and metadata addresses. The [actual local driver](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-context-network-driver-runc-windows-docker.json) and [five-case kernel probe](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-context-network-probe-runc-windows-docker.json) pass with owned resources collected. Format, strict clippy and Windows tests pass. New actual gVisor verification is pending; code support remains absent after a failed probe. [Configuration and primary-source reasoning](docker.md).

- Network initialization commit 0b83286 passes [Windows/Ubuntu CI 45389519051](https://github.com/mark0-cn/GoldenHoop/actions/runs/45389519051), [runc/gVisor CI 45389519170](https://github.com/mark0-cn/GoldenHoop/actions/runs/45389519170) and [S3-compatible CI 45389519126](https://github.com/mark0-cn/GoldenHoop/actions/runs/45389519126). The actual [gVisor optional gate](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45389519170/agent-runsc/context-probe-runsc.json), [private contexts](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45389519170/agent-runsc/contexts-runsc.json), [existing public API](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45389519170/agent-runsc/api-runsc.json) and [S3 API](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45389519126/api-s3/api-s3.json) pass with cleanup confirmed. This resolves the native kernel startup failure; new public-context integration has a separate gate.
- Public Python contexts now connect the optional worker configuration, durable create/run dispatch and recovery, close/cancel/TTL collection and authenticated REST/SSE routes. The worker distinguishes typed refusal before acceptance from uncertain delivery, never recreates a missing dispatched context/run, and escalates uncertain scoped collection to whole-runtime removal. Public event reads bound count/bytes and retain a connection permit for body lifetime. Durable FIFO dispatch and acceptance-time cursors support correct result replay; collected parents with unfinished children remain recoverable. Artifact capability composition is validated before projecting native runtime requirements.
- Rust SDK, Python sync/async SDK and CLI now provide context/run lifecycle, bounded output collection, rich results and resumable context events. Kernel exception, rejection, cancellation, timeout and Unknown are separate observations. Collectors use retained acceptance cursors, and observation failure preserves the run ID or uncertain request key. CLI source comes from a bounded UTF-8 file/stdin, with explicit no-wait acceptance and result-specific exit codes. [All four actual local context client loops](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-context-clients-initial-runc-windows-docker.json) pass, including duplicate-key results without duplicate writes, rich/error output, event resume, queue cancellation, timeout and uncertain crash; async observation cancellation leaves code running once. All 63 Windows/71 Linux Rust tests and 18 Python protocol tests pass, with strict clippy/format validation. The [six initial actual public-context groups](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-context-public-initial-runc-windows-docker.json) and [initial 22-case API regression](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-context-public-runc-windows-docker.json) pass. Their owned resources and temporary files are removed. The full new-client regression is recorded below; actual gVisor/S3 public-context CI remains pending for this increment.

## Next actions

The [separate fixture cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-context-client-fixture-cleanup-windows.json) confirms the owned test image is removed, no owned containers/bundle volumes remain, and useful caches/unrelated resources are retained.

The [22-case full local public API/client regression](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-context-api-clients-runc-windows-docker.json) now passes with all new context bindings, native none-network initialization, prior commands/files/sessions/artifacts and actual API/worker recovery. Owned containers, bundle volumes, service processes and temporary files are confirmed removed. Actual gVisor/S3 public-context CI is the next gate, followed by M2 isolated child sandboxes and M3-M6. Missing Firecracker/KVM and Kubernetes evidence remains a release gate; it does not narrow M1-M6.

- Public-context commit 1330ca2 passes [cross-platform CI 45393987615](https://github.com/mark0-cn/GoldenHoop/actions/runs/45393987615), [runc/gVisor CI 45393987529](https://github.com/mark0-cn/GoldenHoop/actions/runs/45393987529) and [S3-compatible CI 45393987398](https://github.com/mark0-cn/GoldenHoop/actions/runs/45393987398). The [runc API](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45393987529/agent-runc/api-runc.json) and [gVisor API](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45393987529/agent-runsc/api-runsc.json) pass 22 groups each, and [S3 API](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45393987398/api-s3/api-s3.json) passes 25. All three include successful Rust, Python sync/async and CLI code-context loops. Native/private context gates and always-run container/volume/fixture cleanup also pass. API temporary files are confirmed removed. Code contexts are verified on these profiles; M2 isolated child sandboxes remain next, under the [allocation/inheritance/collection contract](isolated-sessions.md). M3-M6 and actual Firecracker/KVM/Kubernetes gates remain unchanged.
- The isolated-session metadata foundation adds optional request controls with unchanged default serialization, checked resource envelopes, immutable sandbox scopes and transactional schema-5 migration. Root reservations charge CPU/memory/tasks once; concurrent children debit only their parent's reserved envelope while consuming global live-object slots. Unknown collection retains allocation, child deadlines clamp to ancestor expiry, termination cascades and parent Complete cleanup requires confirmed child collection. Six new file-backed tests cover reservation/replay/rollback, no double charging, inheritance, hierarchical lifetime/desire, depth/live/history limits and schema-4 migration preserving session/artifact/code identities. Observations in these tests are synthetic. All 72 Windows and 80 Linux Rust tests, strict clippy/format, 18 Python protocol tests and the 65-component schema export pass. Runtime/worker/API/client child integration and actual isolated-session gates remain pending; production profiles still refuse non-default hierarchy controls and do not advertise IsolatedSessions.
- The schema-5 [22-group actual local API/client regression](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-isolated-store-api-runc-windows-docker.json) passes all existing command/file/session/artifact/code behavior, restart/loss/expiry cases and Rust/Python sync/async/CLI loops. Owned containers, volumes, service processes and temporary directories are removed. [Fixture cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-isolated-store-fixture-cleanup-windows.json) confirms the owned kernel-image tag is removed; source, useful build caches and the trusted agent image remain. New schema-5 gVisor/S3 CI is a separate pending gate. These observations establish compatibility of the metadata increment, not actual isolated-child execution.
- Reservation commit d93bcdb passes [Windows/Ubuntu CI 45401267902](https://github.com/mark0-cn/GoldenHoop/actions/runs/45401267902), [runc/gVisor CI 45401268048](https://github.com/mark0-cn/GoldenHoop/actions/runs/45401268048) and [S3-compatible CI 45401267635](https://github.com/mark0-cn/GoldenHoop/actions/runs/45401267635). The schema-5 [runc API](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45401268048/agent-runc/api-runc.json) and [gVisor API](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45401268048/agent-runsc/api-runsc.json) pass 22 groups each; [S3 API](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45401267635/api-s3/api-s3.json) passes 25. Existing context/client gates and cleanup pass. This verifies the metadata increment against these actual backends.
- The child host path now implements authenticated create/pages/scope routes, parent-only resource debits, native own-limit projection, immutable feature checks at acceptance/dispatch, hierarchy-aware pause/resume acknowledgement, atomic failure cascade and recursive collection before parent Complete cleanup. Root reservations do not resize the parent's cgroup. A separate [four-case actual runc native probe](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-isolated-native-probe-runc-windows-docker.json) verifies different limits, private workspace/process/SysV IPC/shared-memory/abstract-socket/loopback boundaries, denied routes and independent child removal, then confirms collection. It never advertises host hierarchy in the native driver. The worker composes IsolatedSessions only after this gate passes. [Five actual public runc groups](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-isolated-public-initial-runc-windows-docker.json) pass concurrent reservation/replay, exact own workload limits, permission/profile/network refusal, failed provisioning, all four hierarchy edges, whole-tree pause and real service restarts, retained own pause, cascade removal after parent loss and paused expiry while the API is down. Owned resources and temporary files are removed.
- Rust and Python sync/async expose child creation, scope/pages and confirmed child leases; CLI adds reservation/ceiling flags and isolated-create/isolated-list/scope. [All four actual child client loops](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-isolated-clients-runc-windows-docker.json) pass including replay without duplicate writes, private workspaces, narrowed leases, independent deletion and parent cascade. Rust also runs a retained-state kernel inside a child; async observer cancellation leaves its child command running once. Cleanup and temporary-file removal are confirmed. All 77 Windows/85 Linux Rust tests, strict clippy/format and 23 Python protocol tests pass. The full combined local API regression and new actual gVisor/S3 child gates remain pending; M2 is not yet declared complete.
- The [initial combined client run](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-isolated-clients-initial-runc-windows-docker.json) retained a successful Rust child/kernel loop but failed to start the Windows CLI. Cleanup completed. [Compiler and process evidence](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-isolated-cli-startup-windows.json) identifies a 1,008,952-byte generated parser frame; splitting flat command declarations into delegated groups reduces the largest frame to 281,696 bytes under the observed unchanged 1-MiB PE stack reserve. Actual process help/startup and the full client retry pass. A portable process-start regression runs without credentials. Temporary layout instrumentation and both diagnostic assembly files are removed; normal build caches remain.
- The [27-group full local API regression](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-isolated-api-clients-runc-windows-docker.json) now passes existing command/file/session/artifact/code behavior, all five child groups and all four clients in one run. [Scoped cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-isolated-fixture-cleanup-windows.json) confirms absence for all five installations used by this increment's native/public/client attempts, including the initial failed run. The owned kernel-image tag is removed; the checked obsolete agent-build identity is already absent. Current trusted agent image, useful caches, source and validation evidence remain. New actual gVisor and S3 child verification is the next gate; M3-M6 and actual Firecracker/KVM/Kubernetes acceptance remain required.
- Child integration commit 432106a passes [Windows/Ubuntu CI 45413002293](https://github.com/mark0-cn/GoldenHoop/actions/runs/45413002293), [runc/gVisor CI 45413002218](https://github.com/mark0-cn/GoldenHoop/actions/runs/45413002218) and [S3-compatible CI 45413002217](https://github.com/mark0-cn/GoldenHoop/actions/runs/45413002217). Both [runc API](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45413002218/agent-runc/api-runc.json) and [gVisor API](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45413002218/agent-runsc/api-runsc.json) pass 27 groups; their separate native isolation probes pass four groups each. [S3 API](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45413002217/api-s3/api-s3.json) passes 30 groups. All three public runs include successful Rust, Python sync/async and CLI child loops. Private/native kernel gates and always-run resource/fixture cleanup also pass; API temporary directories are removed. The isolated-child increment is verified on these profiles.
- The [pinned reference coverage checklist](reference-coverage.md) records six declared code languages. GoldenHoop currently implements and verifies Python; Java, Go, TypeScript, Bash code contexts and JavaScript remain M2 work. Verified shell execution does not count as a Bash kernel. M2 is not declared complete while those adapters are missing. Additional-language work must retain the private IPC/authentication, identity, output and collection boundaries; M3-M6 remain required after it.
- Language authorization now uses an explicit per-profile `code_languages` set in addition to Available and CodeContexts. A reprobe withdraws language observations first; a successful actual Python loop adds Python only after confirmed sandbox collection. Legacy profiles default to no languages. All six target enum names have fixed wire spellings, while unimplemented native adapters are refused before allocation rather than launching Python. All 78 Windows/86 Linux Rust tests and strict clippy/format pass. Local [native contexts (nine groups)](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-language-agent-runc-windows-docker.json), [missing-dependency/refusal checks (two groups)](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-language-missing-runc-windows-docker.json), [optional probe (five groups)](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-language-probe-runc-windows-docker.json) and [full public/client regression (27 groups)](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-language-api-clients-runc-windows-docker.json) pass. [Scoped cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-language-fixture-cleanup-windows.json) confirms probe/API installation resources and the disposable fixture tag are absent; the API harness also confirms service/temp-directory cleanup. Actual gVisor/S3 verification of this metadata increment is pending. The remaining five native language adapters continue within M2 before M3-M6.
- Language authorization commit 8a9f904 passes [Windows/Ubuntu CI 45422444710](https://github.com/mark0-cn/GoldenHoop/actions/runs/45422444710), [runc/gVisor CI 45422444721](https://github.com/mark0-cn/GoldenHoop/actions/runs/45422444721) and [S3-compatible CI 45422444492](https://github.com/mark0-cn/GoldenHoop/actions/runs/45422444492). Both [runc API](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45422444721/agent-runc/api-runc.json) and [gVisor API](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45422444721/agent-runsc/api-runsc.json) pass 27 groups, and [S3 API](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45422444492/api-s3/api-s3.json) passes 30. Each runtime also passes nine private context groups, two missing-language/kernel groups, five optional probe groups and four native isolation groups. Cleanup and API temporary-directory removal are confirmed. This verifies the authorization foundation; it does not establish the remaining five native language adapters.
- Native launch adapters now cover all six target languages. Non-Python kernelspec discovery is limited to fixed system roots/names, bounded regular files, literal argv/env and matching language metadata; workload HOME/workspace cannot select an agent launcher. Dash/colon socket names remain private Unix paths with the same peer UID, HMAC, framing, identity and completion checks. Each optional language candidate uses its own fully collected sandbox; unsupported candidates grant no language and unknown cleanup withdraws the entire optional capability. Acceptance and worker dispatch both require the specific currently probed language. The [18-group actual native runc gate](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-six-language-agent-runc-windows-docker.json) passes all six state/replay/error, cancellation and deadline groups, including forked setsid descendants and queued work. Its six fixture attempts and all private context files/processes are collected. The [five-group six-language driver gate](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-six-language-probe-runc-windows-docker.json) also passes and advertises exactly the six successful languages.
- Real interoperability required pinned native Java IPC, bounded legacy kernel-info compatibility, matching Go toolchain/Cgo dependencies and correct TSLab type-root installation. Kernel-info status omission is accepted only for existing 5.0-5.3 metadata; explicit error/null/unknown and unsupported protocol remain refused, and execute completion still requires an explicit status. The [Java identity diagnostic](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-java-identity-diagnostic-runc-windows-docker.json) distinguishes old helper defaults from actual dedicated UID/proc credentials. [Go diagnostics](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-go-plugin-diagnostic-runc-windows-docker.json) exposed a real 32-MiB scratch exhaustion; [effective mounts](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-tmp-mount-diagnostic-runc-windows-docker.json) then explained compiled-plugin mapping failure. Production scratch is now a bounded 256-MiB executable nosuid/nodev tmpfs charged to the same hard memory limit. Kernel TMPDIR stays inside its private tree for collection. Rootfs, no-new-privileges, dropped identities/capabilities, network denial and no additional swap remain enforced. [The language contract](code-languages.md) records dependency versions, retained compiler diagnostics and underlying interpreter limits; failed attempts remain evidence, not passes.
- All 78 Windows/89 Linux Rust tests, strict format/clippy and 23 Python protocol tests pass. Existing [Python contexts (nine groups)](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-six-language-python-regression-runc-windows-docker.json), [missing-language/kernel refusal (two groups)](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-six-language-missing-runc-windows-docker.json), [Python-only optional probe (five groups)](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-six-language-python-probe-runc-windows-docker.json) and [bounded peer interoperability](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-six-language-peer-regression-runc-windows-docker.json) pass against the new implementation with cleanup confirmed.
- The [initial full local run](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-six-language-api-clients-initial-runc-windows-docker.json) completes 27 actual API groups, including mixed-language retained state across real API/worker restarts and all five isolated-child groups. Its Rust SDK also completes all six languages. The suite then fails because the new Python test helper omitted the required close idempotency key; it remains recorded as failed. After correcting those test calls, the separate [actual client regression](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-six-language-clients-runc-windows-docker.json) passes Rust, Python sync/async and CLI loops for every advertised language, as well as existing commands/files/artifacts/sessions/children. Production code was unchanged for that retry. Both API attempts confirm service/resource and temporary-directory cleanup. [Scoped cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-six-language-fixture-cleanup-windows.json) rechecks four installations and six native fixture attempts, removes the language fixture tag, confirms the Python fixture already absent and checks nine superseded image identities. Current trusted agent, useful build caches, source and evidence remain. Expanded runc/gVisor full 28-group CI and S3 full 31-group CI are the next acceptance gates; M2 is not yet declared complete, and M3-M6 remain required.
- Six-language commit f15e3d9 passes [Windows/Ubuntu CI 45445938119](https://github.com/mark0-cn/GoldenHoop/actions/runs/45445938119). The first [S3 API attempt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45445938149/api-s3/api-s3.json) fails after 15 groups because a later worker probe no longer advertises Java; it is not an acceptance pass. Resource and temporary-directory cleanup are confirmed. The separate [underlying S3 gate](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45445938149/artifact-s3/artifact-s3.json) passes. That failed API harness captured no source/binary fingerprints; none are reconstructed after the fact. The diagnostic increment preserves the same refusal and collection rules, adds opt-in per-candidate phase/timing/failure observations, and captures future API input fingerprints before execution. All 78 Windows/89 Linux Rust tests and strict format/clippy pass; the [five-group actual local optional probe](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-language-probe-observability-runc-windows-docker.json) passes all six languages with 24 positive/negative candidate observations and confirmed collection. A full local API/client retry and the initial runc/gVisor integrated CI remain pending. M2 is not declared complete.
- Six-language commit f15e3d9 passes the complete [runc/gVisor runtime run 45445938177](https://github.com/mark0-cn/GoldenHoop/actions/runs/45445938177). Both [runc API](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45445938177/agent-runc/api-runc.json) and [gVisor API](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45445938177/agent-runsc/api-runsc.json) pass all 28 groups and all six languages in Rust, Python sync/async and CLI. Each runtime also passes 18 native language groups, five six-language optional-probe groups and the preceding agent/driver/Python/isolated/peer gates. All 20 raw runtime records match their tested commit source fingerprints, with confirmed resource and fixture cleanup. The diagnostic commit 5bf9ed3 passes [Windows/Ubuntu CI 45450817845](https://github.com/mark0-cn/GoldenHoop/actions/runs/45450817845) and the [complete 28-group local API/client retry](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-language-probe-observability-api-runc-windows-docker.json); its 78 candidate observations cover 13 worker starts without language or cleanup failure. The first S3 Java absence is not reproduced locally and its cause is not established. [Current local cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-language-probe-observability-cleanup-windows.json) verifies probe/API installations, service absence and disposable fixture removal; the current trusted agent and useful caches remain. Expanded diagnostic runc/gVisor CI and full 31-group S3 CI are still running. M2 is not declared complete.
- M3 preparation adds a [planned enforcement/acceptance contract](egress-and-credentials.md) and a public-dependency host preflight, with no new production network or secret capability. The [first fixture attempt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-netfilter-capabilities-initial-windows-docker.json) stops at a Docker capability-name spelling assertion before execution; the corrected [bridge preflight](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-netfilter-capabilities-windows-docker.json) observes a real unsupported bridge nftables family on this Docker Desktop kernel. The separately requested [inet-only preflight](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-netfilter-inet-capabilities-windows-docker.json) passes only that primitive, verifies exactly NET_ADMIN/no-new-privileges and confirms check-only commands install no candidate table. An earlier inet-only record used an overbroad case label; the final record corrects it and pins the trusted helper to runc. [Scoped cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-netfilter-prerequisites-cleanup-windows.json) rechecks all four fixture attempts and image absence. New Linux Network prerequisites CI requires both inet and bridge families; packet enforcement, DNS, credential handling, live revocation and actual runc/gVisor network boundary gates remain unimplemented/unverified. M3-M6 remain required.
- Diagnostic commit 5bf9ed3 also passes the complete [runc/gVisor runtime run 45450817475](https://github.com/mark0-cn/GoldenHoop/actions/runs/45450817475), with all 20 source-matching raw records retained under that run directory. Both public runtimes pass 28 groups, all four clients and all six languages. However, the [second S3 attempt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45450817894/api-s3/api-s3.json) fails after 27 raw groups when the CLI creates a Java context: kernel startup reports a malformed message. The [next S3 attempt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45455070414/api-s3/api-s3.json) fails after 16 groups and records the same malformed Java startup in a later worker probe after 1.988 seconds. Both attempts retain source/binary fingerprints, confirm resource/temp cleanup and remain failed; passing earlier groups is not a full S3 gate.
- The Java base-kernel publishes an unparented startup status whose context-derived header session is absent/null. A fast subscriber can observe that publication. The new fix authenticates and bounds the four original JSON frames first, then permits only the exact legacy-5.3 unscoped starting notice to be discarded during the first output handshake, with a limit of eight. Such a notice establishes neither epoch nor readiness. Normal decoding, shell messages and post-readiness observations remain strict; matching shell info plus output idle remain mandatory, and no code is retried. Static header-field diagnostics include no payload value. All 81 Windows/94 Linux Rust tests and strict format/clippy pass. Three independent-vector/security regressions and two actual Unix/ZMTP server tests cover authentication, channel, correlation, epoch, flood and post-readiness boundaries. The [18-group actual six-language native gate](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-java-startup-race-six-language-agent-runc-windows-docker.json) and [five-group optional probe](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-java-startup-race-probe-runc-windows-docker.json) pass the current source with confirmed collection. A complete local 31-group S3/API/client run is in progress; expanded runtime/S3 CI of this fix is still required. M2 is not declared complete.
- Network preparation commit 5a533ae passes [Windows/Ubuntu CI 45455070323](https://github.com/mark0-cn/GoldenHoop/actions/runs/45455070323) and [Linux Network prerequisites CI 45455070339](https://github.com/mark0-cn/GoldenHoop/actions/runs/45455070339). The [raw preflight](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45455070339/network-prerequisites/network-prerequisites.json) confirms both inet and bridge check-only transactions on the observed Azure Linux kernel, exactly NET_ADMIN/no-new-privileges and no candidate table installation. Its owned container and image are removed; fingerprints match the tested commit. This establishes host primitives only. The planned datapath still needs actual runc/gVisor packet, DNS, live-change and credential tests, followed by M4-M6.
- Java startup fix e96da9f passes [Windows/Ubuntu CI 45459740133](https://github.com/mark0-cn/GoldenHoop/actions/runs/45459740133) and the [complete local 31-group S3/API/client suite](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-java-startup-race-api-s3-runc-windows-docker.json). All 131 input fingerprints match, 96 candidate observations cover 16 worker starts without a probe/collection failure, and Rust, Python sync/async and CLI complete all six languages. All three S3 recovery/race groups pass. [Scoped cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-java-startup-race-cleanup-windows.json) rechecks the probe/API installations and six native attempts, confirms service/temp cleanup, removes the language fixture, and records the RustFS fixture removal; the previous agent identity is already absent. The current trusted agent and useful caches remain. Full Linux S3 and runc/gVisor CI of this fix remain running, so M2 is not yet declared complete.
- The [IPv4 routed-filter mechanism prototype](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-ipv4-routed-prototype-owned-runc-windows-docker.json) passes five local runc groups. Its independent inet table quarantines an owned bridge before workload start; unprivileged UID/caps/no-new-privileges and actual configured limits are checked. Live owned TCP/UDP/gateway services supply nonce-echo controls. Direct receiver-IP traffic demonstrates default denial, exact TCP admission, denial of another TCP port/UDP/host input, and denial of subsequent data on an established connection with kernel counters. Docker Desktop reports loopback-only receiver bindings; all workload probes use its routed IP. This is a fixture mechanism, not a production network-policy pass: DNS, IPv6, same-bridge Ethernet, TLS/credentials, actual socket/conntrack collection, durable revisions and hierarchy integration remain pending. New Linux runc/gVisor mechanism jobs keep that scope explicit.
- Prototype failure evidence is retained: the [first attempt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-ipv4-routed-prototype-runc-windows-docker.json) refuses unexpected receiver port metadata before a workload starts; the [next attempt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-ipv4-routed-prototype-loopback-runc-windows-docker.json) exposes Windows text-pipe CRLF conversion, fixed by transporting raw UTF-8 stdin bytes. Both collect their resources. The [following attempt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-ipv4-routed-prototype-binary-runc-windows-docker.json) leaves cleanup unknown when nft 1.0.6 omits table comments from JSON. Its native listing retains the exact owner marker. [Recovery](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-ipv4-routed-prototype-recovered-cleanup-windows.json) verifies that marker plus both scoped interface matches, removes the owned table/helper/networks/image and confirms absence; the original failed report is not rewritten. The corrected gate verifies the native table-level marker when JSON omits it and confirms all owned rule/container/network/image collection. All four attempt scopes were rechecked absent. M3 production capabilities remain unavailable and M4-M6 remain required.
- M2 acceptance is complete at e96da9f: [Windows/Ubuntu CI 45459740133](https://github.com/mark0-cn/GoldenHoop/actions/runs/45459740133), [runc/gVisor CI 45459741064](https://github.com/mark0-cn/GoldenHoop/actions/runs/45459741064) and [S3 CI 45459740159](https://github.com/mark0-cn/GoldenHoop/actions/runs/45459740159) all pass. [runc API](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45459741064/agent-runc/api-runc.json) and [gVisor API](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45459741064/agent-runsc/api-runsc.json) each pass all 28 groups; [S3 API](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45459740159/api-s3/api-s3.json) passes all 31 groups. Every public run completes all six languages with all four clients, alongside private/driver/isolated/peer and storage gates. All 22 raw runtime/storage records match the tested source; owned fixture/resource cleanup and API temp-directory removal are confirmed. No optional-language probe errors remain in these runs. AWS itself, Firecracker/KVM and Kubernetes remain separately unverified. M3-M6 remain required.
- The first [Linux IPv4 mechanism matrix](https://github.com/mark0-cn/GoldenHoop/actions/runs/45464839560) fails its positive TCP admission on both runtimes after proving initial denial; the [runc](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45464839560/network-ipv4-runc/network-ipv4-runc.json) and [gVisor](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45464839560/network-ipv4-runsc/network-ipv4-runsc.json) records retain live host controls, actual topology, source hashes and confirmed cleanup. Host packet-filter prerequisites still pass. These failures do not establish a Linux egress capability; fixture publication/routing and downstream host filters need investigation.
- The new Rust goldenhoop-policy compiler adds bounded typed targets and canonicalization before core admission. It validates IDNA/DNS labels and wildcard boundaries, strict IP/CIDR forms, mapped IPv4, explicit network addresses, raw rule/port quotas and supported TCP port scopes, while refusing ambiguous numeric hosts, URIs, control/whitespace, port zero and domain-plus-port rules. Errors contain no supplied target. It performs no DNS or packet/credential work and grants no capability. Seven parser/security groups plus one core feature/admission regression pass; all 89 Windows/102 Linux Rust tests, strict format/clippy and offline workspace checking pass. The [20-group actual API regression](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-policy-validation-api-runc-windows-docker.json) passes default lifecycle/recovery/child behavior and actual nondefault-network refusal, without a kernel image or SDK extension; it is separate from the earlier complete M2 gates. The [five-group six-language driver regression](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-policy-validation-language-probe-runc-windows-docker.json) also passes the current core with no NetworkPolicy capability.
- The updated [five-group local IPv4 prototype](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-policy-validation-ipv4-prototype-runc-windows-docker.json) passes with explicit loopback publication and current owner-marker handling. [Scoped cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-policy-validation-cleanup-windows.json) rechecks both probe/API installations and the network attempt, validates source fingerprints, removes disposable image tags and confirms no API/worker process remains. The previous agent identity is already absent; the current trusted image, useful caches and evidence remain. To investigate the Linux positive-admission failures, CI now explicitly uses routed-only receiver publication and refuses any host port; on failure it captures the actual owned filter and ephemeral host nftables/iptables/routes. Local runs cannot enable this broad CI diagnostic flag. This is a fixture correction awaiting real Linux runc/gVisor results, not a production network grant. M3 remains incomplete and M4-M6 remain required.
- Policy compiler commit afb058a passes [Windows/Ubuntu CI 45468753905](https://github.com/mark0-cn/GoldenHoop/actions/runs/45468753905). Its [Linux network matrix 45468753824](https://github.com/mark0-cn/GoldenHoop/actions/runs/45468753824) still fails positive admission on both runtimes, with confirmed cleanup and source-matching raw records. The owned allow rule counts both SYNs, while the captured Docker raw PREROUTING rule drops return packets to the unpublished guest IP from another interface; the guest bridge explicitly disabled source NAT. The fixture now uses standard Docker masquerading on that owned bridge so accepted replies traverse connection tracking. Its scoped forward policy runs before POSTROUTING NAT; no global firewall or Docker-owned rule is modified. The [five-group actual local retry](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-ipv4-nat-return-prototype-runc-windows-docker.json) passes and confirms table/container/network/image removal. Linux runc/gVisor retesting remains pending. Production network, DNS, credentials, keys/audit and M4-M6 are still required.

- Network return-path fix 9d906f7 passes [Linux matrix 45470672320](https://github.com/mark0-cn/GoldenHoop/actions/runs/45470672320): four host prerequisite groups and five IPv4 mechanism groups on each of actual runc and gVisor. All three raw records are archived under [evidence/ci-45470672320](https://github.com/mark0-cn/GoldenHoop/tree/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45470672320); every recorded source hash matches immutable Git source and all cleanup states are complete. The downloaded copies were removed only after byte-for-byte archival verification.
- The Rust candidate decision increment passes 94 Windows and 107 Linux workspace tests, strict formatting and warnings-denied clippy. Linux evidence was recovered from completed BuildKit history f93v6jpz9xaxhs5p7tviqx7d9 rather than treating a detached build as success. Five new groups exercise deny precedence, operator authority and TCP caps, hierarchy intersection, transport validation and separation of DNS from address permissions. This model performs no I/O or grant installation and advertises no production capability. The superseded task-owned agent image was collected after verifying it had no tags or containers. M3 remains in progress; M4-M6 remain required.

- The trusted Rust host adapter increment adds a private bounded stdio controller, allocation/bridge alias/ifindex ownership, a host-network abstract Unix controller lock, quarantine-first installation, revision-checked atomic nft replacement with kernel readback, and ten-second kernel liveness leases. Static IP/CIDR and TCP-port policies implement user hierarchy and operator authority; domain rules explicitly refuse until trusted DNS leases exist. Mutation uncertainty blocks renewal and further allows until confirmed quarantine. Deleting a filter requires the bridge to be absent first. The host binary is in the separate host-egress image target, outside the default guest agent image. No production capability is granted.
- This increment passes 97 Windows/111 Linux tests, strict formatting and warnings-denied clippy, including bounded/redacted control framing. The [13-group actual local runc suite](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-rust-host-adapter-runc-windows-docker.json) proves positive controls, CIDR/hierarchy and deny/operator/TCP-cap precedence, malformed/stale/foreign allocation refusal, live-bridge deletion refusal, exclusive controllers, kernel lease expiry after controller exit, restart quarantine, independent existing-flow tightening and confirmed collection. All 15 recorded source fingerprints match. The [initial fixture failure](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-rust-host-adapter-initial-runc-windows-docker.json) reused an already timed-out socket for a second counter assertion; it remains a failure with complete cleanup. The corrected tightening test establishes a new usable stream first.
- [Scoped cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-rust-host-adapter-cleanup-windows.json) confirms both attempts have no containers/networks or owned tables, removes the disposable fixture/controller image tags and superseded agent images, and retains only the current trusted image, useful caches, source and evidence. The expanded Linux network workflow will run the original mechanism oracle and actual Rust controller on both runc and gVisor, with image collection even after failures. That new Linux matrix is pending. M3 DNS/IPv6/Ethernet/integrated policy/credentials/keys/audit and all M4-M6 work remain required.

- Host adapter commit 487e6df passes [actual Linux network CI 45475723681](https://github.com/mark0-cn/GoldenHoop/actions/runs/45475723681): host prerequisites 4, independent IPv4 mechanism 5 per runtime, and Rust adapter 13 per runtime, including actual gVisor. All five raw records are archived under [evidence/ci-45475723681](https://github.com/mark0-cn/GoldenHoop/tree/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45475723681); every source fingerprint matches immutable commit 487e6df, every cleanup state is complete, and the completed CI jobs also collect the disposable host image. Temporary downloads were removed after byte-for-byte archival verification. This verifies the partial static-address component, not integrated NetworkPolicy or completed M3.

- The DNS wire/upstream increment passes 105 Windows/119 Linux workspace tests plus strict formatting and warnings-denied clippy. Eight new groups cover pre-decode bounds, query/policy matching, CNAME/source/TTL and address filtering, stale/wrong/failed/expired/extended grant receipts, bounded acknowledgement time, AAAA/negative/truncation behavior, actual UDP malformed-message survival and TCP fallback/EOF refusal. A Windows WSAEACCES fixture failure was corrected by allocating TCP first and requiring the matching UDP endpoint with bounded allocation attempts; no system port settings changed. The trusted source/lookup/revision/expiry handshake is a protocol interface with mock-installer unit evidence, not an installed DNS grant.
- [Validation and cleanup evidence](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-dns-protocol-validation-windows.json) bind the new source hashes to those gates and confirm three superseded task-created agent images are absent. Only the current trusted agent, source, evidence and useful caches remain in that cleanup scope. The five already-accepted 487e6df Linux network records are preserved with immutable source verification. DNS kernel leases/ledger/listener/redirection, full IPv6/Ethernet/integrated policy, credentials, scoped keys and audit are still required in M3; all M4-M6 gates remain required.

- The logical DNS source-credit increment passes 112 Windows/126 Linux workspace tests, strict formatting and warnings-denied clippy. Six ledger groups verify that live aliases may protect a shared IP while expired original sources remain invalid; replacement/negative answers affect only their own source; user/operator memberships remain separate; replay, effective revision, lookup/sandbox expiry and quotas cannot widen a credit; and cancelled/wrong/stale/late installation acknowledgements hold Unknown. A seventh group proves held requests cannot send upstream traffic, reprepare a response or reach installation after their absolute freshness window.
- [Validation and scoped image cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-dns-source-ledger-validation-windows.json) record source hashes and collection of the previous task-created agent image. Current budgets are 256 sources/2048 authority-address memberships/512 recent lookup tokens per book, with no silent eviction of live credits. `begin` marks Unknown before kernel mutation; only revision/transaction-matching readback permits logical commit, while recovery requires real quarantine. This is ledger/unit evidence with no concrete nft DNS installer or frontend and no new NetworkPolicy grant. The earlier DNS wire commit 405cacd passes portable CI 45479290453 and Network boundary CI 45479290475. Full M3 and M4-M6 remain required.

- The unreferenced DNS kernel-set increment passes 115 Windows/129 Linux workspace tests, strict formatting and warnings-denied clippy. `StagedSets` uses generated allocation-bound names and absolute source deadlines, omits zero/permanent timeouts, and confirms family/address plus source-bounded live expiry from native kernel readback. Two new groups cover bounded duration precision and safe acceptance of kernel timeout quantization while rejecting late/expired/foreign/malformed entries. A further ledger regression separates same-name A/AAAA credits so one family's negative answer cannot revoke the other.
- Actual no-hook probes found nft JSON timeout/expiry in integer seconds, native millisecond precision and a requested 9749ms configured timeout reading back as 9748ms. The wrong-unit and literal-equality failures remain failed records, each with complete cleanup. Readback now bounds actual expiry against source deadlines and accounts for the kernel tick/display quantum on supported x86 Linux hosts. The [final actual Rust probe](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-dns-set-rust-tick-guard-windows-docker.json) passes with all 17 source hashes matching, staged sets confirmed absent, ledger uncommitted and no packet hook installed. This is a prerequisite observation, not a DNS grant or network capability.
- [Scoped cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-dns-set-cleanup-windows.json) confirms all eight probe containers/networks and their owned tables are absent, removes their disposable host images and two superseded agent images, and retains the current trusted agent, source, useful caches and evidence. The expanded Linux host job now runs the Rust staging probe. Actual activation, DNS installer/frontend/transparent resolver, IPv6/L2 packet gates, credentials/keys/audit and all M4-M6 work remain required.

- The concrete private-control DNS increment implements trusted quarantine-only upstream/lifetime configuration, DNS-enabled policy compilation, staged kernel membership installation, atomic chain-reference/transaction activation, post-activation readback, and actual source-book commit before answer encoding. DNS operations never refresh the global controller lease; conservative lease/source/address deadlines bound the receipt. Effective name/authority/revision and static address restrictions are rechecked after resolution. Default host mode and all production profiles still refuse unsupported dynamic networking.
- The [23-group actual runc gate](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-private-dns-runc-windows-docker.json) passes, including all prior 13 controller groups and ten DNS groups: actual TCP/UDP grants; no upstream query for denied names; source expiry denying existing/new flows under live heartbeat; shared-IP source separation; negative AAAA preserving A; DNS traffic unable to renew the trusted lease while its IP set remains live; policy replacement revocation; operator DNS allow/user deny precedence; operator IP deny refusing an answer/grant; and TCP floor precedence. All 25 recorded source hashes match. The earlier [22-group initial pass](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-private-dns-initial-runc-windows-docker.json) is retained as an earlier fixture revision.
- Rust gates pass 116 Windows/130 Linux tests, format and warnings-denied clippy, including a new authenticated-source/address precedence regression. [Scoped cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-private-dns-cleanup-windows.json) confirms both exact installations and tables are collected, removes the disposable fixture/controller tags and two superseded agent images, and retains source, evidence, current agent and useful caches. The Linux network matrix now runs this expanded suite on actual runc and gVisor. The private control resolver is real packet-grant evidence, not a workload resolver or a production NetworkPolicy grant. Full M3 DNS frontend/redirection/embedded resolver, IPv6/L2/metadata/failure/recovery/connection modes, credentials, scoped keys and audit plus all M4-M6 work remain required.

- Private DNS commit e220f86 passes [portable CI 45493820728](https://github.com/mark0-cn/GoldenHoop/actions/runs/45493820728) and [Linux network CI 45493820848](https://github.com/mark0-cn/GoldenHoop/actions/runs/45493820848). The latter passes four host prerequisite groups, the actual unreferenced Rust set probe, five independent IPv4 groups per runtime and all 23 private-DNS/controller groups per runtime, including actual gVisor. All six raw records are archived under [evidence/ci-45493820848](https://github.com/mark0-cn/GoldenHoop/tree/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45493820848); each recorded source hash matches immutable e220f86 and each cleanup state is complete. Automatic approval review rejected deleting the six-file CI download scratch directory with reason `blocked by policy`; the duplicate downloads remain recorded rather than being claimed collected.
- The workload DNS increment adds bounded paired UDP/TCP listeners on the kernel-observed owned gateway, a quarantine-protected endpoint with socket rebind before service, per-interface port-53 interception and narrowly scoped OUTPUT translation for Docker's embedded DNS. A different bridge cannot borrow that listener's allocation identity. The serial controller preserves bounded partial control frames across workload DNS activity and explicitly collects transport workers on normal shutdown. All 117 Windows/131 Linux Rust tests, strict formatting, warnings-denied clippy and Linux musl builds pass; the new error-wire regression proves bounded responses with no echoed address/authority/additional records.
- The [30-group actual local runc contract](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-workload-dns-runc-windows-docker.json) passes all inherited static/private-DNS cases and seven workload boundary groups: direct owned gateway, arbitrary IPv4 UDP/TCP 53, denied-name upstream suppression, Docker embedded resolver, foreign-bridge refusal, malformed/oversized/truncated wire refusal and partial private control-frame preservation. The [initial 29-group run](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-workload-dns-initial-runc-windows-docker.json) also passes before the added malformed-input group. Both runs confirm their owned table, network and container collection. Production NetworkPolicy is still unavailable; actual Linux runc/gVisor frontend CI is pending. Full IPv6/L2/metadata, policy recovery/connection modes, credentials, scoped keys/audit and all M4-M6 work remain required.
- [Scoped frontend cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-workload-dns-cleanup-windows.json) rechecks both attempts' container/network absence and recorded table collection, validates all 28 final source fingerprints, confirms the disposable tags and four superseded image identities are absent, and retains the current trusted agent and useful caches. The six CI duplicate downloads and four earlier API temporary files remain because automatic approval review rejected deletion with `blocked by policy`; neither directory is claimed collected or retried.
- Frontend commit 352621f passes [portable CI 45498149878](https://github.com/mark0-cn/GoldenHoop/actions/runs/45498149878). In [Linux network CI 45498149934](https://github.com/mark0-cn/GoldenHoop/actions/runs/45498149934), the host gates and all runc groups pass, including the full 30-group frontend contract. Isolated gVisor passes the static/private/direct/intercepted DNS checks but fails at Docker's 127.0.0.11 embedded resolver with ConnectionRefusedError. That documented runtime limitation is a failed acceptance attempt, not permission to select host networking or a weaker runtime. All six raw records are retained under [evidence/ci-45498149934](https://github.com/mark0-cn/GoldenHoop/tree/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45498149934), every source fingerprint matches immutable 352621f, and all cleanup states are complete. They were downloaded directly into the evidence archive with no extra scratch copy.
- The resolver gate now provisions a generation-owned Docker volume file subpath, read-only at /etc/resolv.conf, containing only the verified policy gateway and bounded resolver options. It is written/read back before workload start and the parent volume is not exposed. Both profiles must pass this controlled configuration; a separate runc gate preserves Docker embedded-resolver compatibility. Both paths now require actual libc getaddrinfo, while owned configuration must be unwritable. The local [owned resolver](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-owned-resolver-runc-windows-docker.json) and [embedded resolver](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-embedded-resolver-runc-windows-docker.json) pass all 30 groups each on actual runc, with all 28 source hashes matching. An [initial bind-mount rejection](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-owned-resolver-initial-failure-runc-windows-docker.json) remains failed and collected; the supported volume-subpath/NoCopy path is the implemented fixture.
- [Resolver cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-resolver-compatibility-cleanup-windows.json) rechecks all three attempts' containers, networks, configuration volumes and recorded table collection, removes both disposable image tags and retains the unchanged trusted agent. Rust production source remains identical to verified 352621f (117 Windows/131 Linux tests); this increment changes fixture provisioning and real CI acceptance. Actual isolated-gVisor controlled-resolver verification is pending. No production network capability is added; IPv6/L2/metadata, durable policy/connection modes, credentials/keys/audit and M4-M6 remain required.
- Resolver fix 6d70ea5 passes [portable CI 45500868371](https://github.com/mark0-cn/GoldenHoop/actions/runs/45500868371) and [actual Linux network CI 45500868412](https://github.com/mark0-cn/GoldenHoop/actions/runs/45500868412). Both actual runc/gVisor pass all 30 owned-resolver/frontend groups including libc resolution; runc also passes all 30 embedded-resolver groups. Existing five-group independent IPv4 contracts, host prerequisites and the actual Rust unreferenced-set probe pass. All seven raw records under [evidence/ci-45500868412](https://github.com/mark0-cn/GoldenHoop/tree/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45500868412) have complete cleanup and source fingerprints matching immutable 6d70ea5. The gVisor resolver failure is resolved with its isolated network stack preserved.
- The Rust Ethernet increment adds an explicit quarantine-only immutable route-only floor, complete kernel rule-shape verification, observed-guard adoption on attachment, refusal when a required guard is missing, and atomic owned inet/bridge collection after actual bridge removal. It leaves direct same-bridge forwarding denied across user policies, DNS grants and controller loss. All 119 Windows/133 Linux tests, formatting, warnings-denied clippy and Linux musl builds pass. Two readback groups distinguish genuine scoped drops from foreign, missing, changed or injected observations.
- The [four-group local unavailable gate](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-ethernet-unavailable-runc-windows-docker.json) observes Docker Desktop's missing bridge-family support independently, then proves actual install refusal/Unknown, denied allow/renew, no workload publication and collection. This is not a positive Ethernet enforcement pass. The [two-group raw-frame control](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-ethernet-raw-positive-control-windows-docker.json) proves the trusted narrow NET_RAW diagnostic exchanges nonce frames, then collects its containers/network. The [30-group actual IPv4/DNS regression](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-ethernet-ipv4-regression-runc-windows-docker.json) passes against the new manager. The Linux workflow adds the separate actual runc/gVisor Ethernet gate with independent nonce controls and controller-loss coverage; those positive results are pending. NetworkPolicy stays unavailable, and the remaining M3 plus all M4-M6 requirements are preserved.
- [Ethernet increment cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-ethernet-cleanup-windows.json) validates every source fingerprint in those three final local records, rechecks exact containers/networks/configuration-volume absence and recorded table collection, and confirms no network-contract labelled resource remains. Both disposable image tags and the superseded trusted agent identity are absent. Current source, evidence, agent and useful caches remain; previously policy-blocked temporary files were not retried or claimed collected.
- Ethernet commit dd4c2d0 passes [portable CI 45503662144](https://github.com/mark0-cn/GoldenHoop/actions/runs/45503662144) and [actual Linux network CI 45503662097](https://github.com/mark0-cn/GoldenHoop/actions/runs/45503662097). Actual runc and gVisor each pass all 35 Ethernet groups, including independent nonce-frame success, same-bridge and non-IP gateway drops, controller-loss persistence, restart and atomic owned-table collection. The three existing 30-group resolver contracts, two independent five-group IPv4 contracts and host gates also pass. All nine archived raw records under [evidence/ci-45503662097](https://github.com/mark0-cn/GoldenHoop/tree/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45503662097) have complete cleanup and source fingerprints matching immutable dd4c2d0. Full source integrity and production NetworkPolicy remain separate requirements.
- The IPv6 increment adds kernel-observed dual-stack gateway addresses, paired protected/rebound listeners, family-specific port-53 interception, bounded shared 16-entry/16-permit transport, bounded datagram sends and scoped hop-limit/code-checked neighbor infrastructure. Subsequent address changes/ambiguity refuse new policy/lease/DNS installation. All 120 Windows/134 Linux Rust tests, strict formatting, warnings-denied clippy and Linux musl builds pass. No network capability is added.
- The [38-group actual local component contract](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-ipv6-component-runc-windows-docker.json) passes all inherited IPv4/DNS groups and actual IPv6 routing denial/admission, ports/hierarchy/CIDR, UDP/TCP DNS interception and AAAA-backed packets/libc resolution, denied upstream suppression, shared-family pressure/recovery, foreign IPv6 bridge refusal, address-ambiguity failure/quarantine recovery and source-expiry denial of established/new traffic while the controller remains live. The [initial 37-group run](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-ipv6-component-initial-runc-windows-docker.json) also passes before the extra ambiguity case. Both are explicitly component-only on the Desktop kernel; neither substitutes for the new combined runc/gVisor Ethernet+IPv6 workflow gate, whose results are pending. ARP/ND and packet-source integrity, protected metadata/private endpoints, both connection modes, durable integrated policy, credentials/keys/audit and all M4-M6 remain required.
- [Scoped IPv6 cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-ipv6-cleanup-windows.json) verifies both exact attempts' container/network/configuration-volume absence and recorded table collection. All 32 final acceptance source fingerprints match; the initial record remains a prior harness variant. All network-contract labelled resources, both disposable image tags and the superseded trusted agent identity are absent. Source, evidence, current agent and useful caches remain; previously blocked scratch deletion was not retried. Failure cleanup now permits uncertain inspection but still requires actual owned removal/absence before reporting completion.
- IPv6 commit 96e52f8 passes [portable CI 45507399145](https://github.com/mark0-cn/GoldenHoop/actions/runs/45507399145), [runtime CI 45507399255](https://github.com/mark0-cn/GoldenHoop/actions/runs/45507399255), [S3-compatible CI 45507399295](https://github.com/mark0-cn/GoldenHoop/actions/runs/45507399295) and [Linux network CI 45507399371](https://github.com/mark0-cn/GoldenHoop/actions/runs/45507399371). Actual runc and gVisor each pass all 44 combined Ethernet/IPv6/DNS groups. Existing 35-group Ethernet, 30-group resolver and independent IPv4/host gates also pass. All 11 raw network records are archived directly under [evidence/ci-45507399371](https://github.com/mark0-cn/GoldenHoop/tree/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45507399371); every recorded source fingerprint matches immutable 96e52f8 and all cleanup states are complete. This accepts the combined component contract; production NetworkPolicy and full M3-M6 remain required.
- The source-binding increment implements trusted quarantine-only endpoint admission, independently verified bridge-port/gateway identity, immutable allocated Ethernet/IP/ARP/ND constraints, bounded digest/version descriptor adoption, complete semantic rule readback and atomic owned-table collection after bridge removal. It passes 122 Windows/136 Linux Rust tests, strict format/clippy and Linux musl builds. Two portable groups cover independent MAC-to-link-local byte vectors and malformed/foreign/family-mismatched endpoint refusal. Production driver integration and NetworkPolicy remain unavailable.
- The [40-group actual local prerequisite](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-source-fixture-probe-runc-windows-docker.json) passes all inherited IPv4/IPv6/DNS component groups, trusted provider/namespace/host-port mapping, receiver-confirmed MAC/IP spoof positive controls and explicit missing-Ethernet source-admission refusal. All 38 source fingerprints match. The earlier 40-group variant and initial harness failure remain preserved, each with complete cleanup. This probe deliberately installs no source table; it cannot establish successful source filtering.
- The [exact-stdin check-only prerequisite](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-source-native-preflight-windows-docker.json) verifies the complete native batch reached NFT, observes this Desktop kernel's bridge-family unavailability and confirms no candidate table/helper remains. The missing-stdin attempt is explicitly invalid; the correct-stdin NFT 1.0.6 named-target syntax failure is preserved and corrected with raw transport target fields. Actual positive source filtering, canonical ARP/ND admission and forged-frame denial on runc/gVisor are new Linux CI gates and remain pending. Fragment/extension adversarial behavior, protected endpoints, connection modes, durable integrated policy, credentials/keys/audit and all M4-M6 remain required.
- [Scoped source cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-source-cleanup-windows.json) rechecks all seven exact attempts' containers/networks/volumes and actual candidate table absence, verifies the current fixture/native source fingerprints, removes the disposable fixture/controller tags and confirms four superseded agent identities are absent. No network-contract labelled resource remains. Current source, evidence, trusted agent and useful caches remain. Previously policy-blocked scratch deletion was not retried or claimed collected.
- Kernel-hook review found that the early source chain precedes bridge conntrack, where `ct state invalid` also describes ordinary not-yet-tracked frames. That condition is removed; source admission checks original frame/header identity. The fix passes 122 Windows/136 Linux Rust tests, strict format/clippy and musl builds. Source commit e3de666 passes [portable CI 45515012141](https://github.com/mark0-cn/GoldenHoop/actions/runs/45515012141); its actual source enforcement run is still pending and is not accepted as a positive source result.
- The expanded [41-group local prerequisite](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-source-fragment-fixture-probe-runc-windows-docker.json) passes with all 38 source fingerprints matching. Actual controlled receiver logs confirm both legitimate and spoofed IPv4/IPv6 fragments plus Hop-by-Hop/Destination option data arrive before enforcement; legitimate vectors receive real replies. The full Linux source contract now requires normal fragment/extension admission, per-chain foreign-source drops and fragmented/extension-wrapped or malformed-hop/code ND drops. Those enforcement results remain pending. The [updated exact-stdin prerequisite](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-source-pretrack-native-preflight-windows-docker.json) remains explicitly check-only/kernel-unavailable. [Scoped cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-source-fragment-cleanup-windows.json) rechecks both attempts and candidate tables, collects both disposable tags, confirms the superseded agent identity absent and retains the current agent/cache/source/evidence. No network capability is added; full M3-M6 remain required.
- Initial source commit e3de666 fails [Linux network CI 45515012296](https://github.com/mark0-cn/GoldenHoop/actions/runs/45515012296) on both runtimes at source-table confirmation, before positive source packet admission. Existing 44-group IPv6, 35-group Ethernet, 30-group resolver and independent IPv4/host gates still pass. All 13 raw records are preserved directly under [evidence/ci-45515012296](https://github.com/mark0-cn/GoldenHoop/tree/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45515012296) with byte hashes and immutable-source checks in the [archive manifest](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-source-ci-45515012296-archive.json); all cleanup states are complete. This is a failed source gate, not an accepted installation.
- Actual NFT readback omits implied EtherType/protocol predicates, reorders pure conjunctions, coalesces ND option fields and uses named ARP protocol/ICMP code constants. Verification now canonicalizes only those proven equivalent forms, preserves rule order/verdicts and exact source values, and renders the option as one exact 64-bit match. Two regressions use unmodified native runc/gVisor captures from both attempts and reject missing/widened/reordered predicates, corrupted option/flag/code values and injected side effects. The initial early-CT captures remain rejected; corrected captures match directly. Actual full source enforcement remains pending. New source records also persist the trusted allocation for complete replayable ownership evidence.
- The early-CT fix c3ca04c passes [portable CI 45516539566](https://github.com/mark0-cn/GoldenHoop/actions/runs/45516539566); [Linux network CI 45516539611](https://github.com/mark0-cn/GoldenHoop/actions/runs/45516539611) still fails source confirmation before positive source packet tests on both runtimes. Actual fragmented/extension-wrapped UDP positive controls pass before binding; existing independent/IPv4/DNS/Ethernet/IPv6 gates pass. All 13 raw records under [evidence/ci-45516539611](https://github.com/mark0-cn/GoldenHoop/tree/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45516539611) have complete cleanup and source hashes matching immutable c3ca04c, recorded in the [archive manifest](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-source-ci-45516539611-archive.json). The comparison correction uses these real captures; it does not relabel either failed run as accepted.
- The final comparison correction passes 124 Windows/138 Linux Rust tests, strict format/clippy and musl builds. All four unmodified native regression captures match their archived raw records; the two corrected captures compare directly while the early-CT variants remain rejected. The [current exact-stdin prerequisite](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-source-readback-native-preflight-windows-docker.json) has matching compiler-source fingerprints and remains explicitly bridge-kernel-unavailable/check-only. A [fixture build-order failure](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-source-readback-fixture-build-initial-failure-windows.json) created no test resources and was corrected by rebuilding the collected owned controller image before its dependent fixture. [Scoped cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-source-readback-cleanup-windows.json) rechecks both native attempts/candidate tables, both 13-record CI archives, all labelled resources, disposable tags and superseded image identities; current source, regression data, evidence, agent and useful caches remain. The full CI source gate also requires actual zero-capability workload IPv4/IPv6 TCP/UDP admission after binding, alongside the trusted raw-frame diagnostics. Positive source enforcement and full M3-M6 remain required.
- Source comparison commit 57eb51e passes [portable CI 45519442479](https://github.com/mark0-cn/GoldenHoop/actions/runs/45519442479) and [S3-compatible CI 45519442520](https://github.com/mark0-cn/GoldenHoop/actions/runs/45519442520). [Linux network CI 45519442419](https://github.com/mark0-cn/GoldenHoop/actions/runs/45519442419) confirms the source table on actual runc/gVisor and preserves IPv4 TCP/UDP admission, but fails IPv6 TCP. Source counters show valid IPv6 returning from its subchain into the parent's final drop. All 13 raw records under [evidence/ci-45519442419](https://github.com/mark0-cn/GoldenHoop/tree/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45519442419) have complete cleanup and immutable source hashes, recorded in the [archive manifest](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-source-ci-45519442419-archive.json). Matching a kernel table did not establish successful packet admission; neither failed source run is relabelled accepted.
- Source ARP/IPv6/ND dispatch now uses `goto`, preserving valid subchain returns without resuming in the parent deny tail. Later Ethernet/inet restrictions remain independent. Historical jump/return captures must refuse the current graph; their representation-only regressions explicitly use the historical declared graph. The [42-group local prerequisite](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-source-goto-fixture-probe-runc-windows-docker.json) passes with all 40 source fingerprints matching, including an actual temporary inet jump/drop versus goto/return IPv4/IPv6 TCP/UDP comparison, plus prior dual-stack/DNS/source-vector controls. This is a real control-flow prerequisite, not positive bridge/source enforcement. Both full Linux source gates remain required.
- The [trusted destination-floor model](destination-floor.md) adds bounded canonical host/control pins and administrator-only private exceptions, protected metadata/platform/native-family ranges, conservative standard-translation refusal and version-bound deterministic scope identity. Four regressions cover independent boundary vectors, non-exempt host/control/metadata addresses, strict parsing/quotas and canonical identity. It installs no kernel rule, authorizes no DNS grant and advertises no capability; actual topology observation, immutable packet/DNS integration and durable recovery remain required. Combined Rust gates pass strict format/clippy, 128 Windows/142 Linux tests and musl builds.
- [Scoped goto-increment cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-source-goto-cleanup-windows.json) verifies the 42-group record/source fingerprints, actual inet/Ethernet/source/control-flow table absence, all task containers/networks/volumes, both disposable tags, superseded agent identities and the complete 13-record CI archive. Current source, regression data, evidence, trusted agent and useful caches remain; previously policy-blocked scratch deletion was not retried. Full M3-M6 remains the active objective.

- Source control-flow fix b2fdeef passes [portable CI 45523652436](https://github.com/mark0-cn/GoldenHoop/actions/runs/45523652436), [runtime CI 45523652500](https://github.com/mark0-cn/GoldenHoop/actions/runs/45523652500), [S3-compatible CI 45523652543](https://github.com/mark0-cn/GoldenHoop/actions/runs/45523652543) and [network CI 45523652575](https://github.com/mark0-cn/GoldenHoop/actions/runs/45523652575). Both actual runc/gVisor pass all 54 source groups: zero-capability workload IPv4/IPv6 TCP/UDP, native/foreign MAC/IP, VLAN, valid and foreign fragments/extensions, canonical ARP/ND replies, forged neighbor fields, controller loss/restart and actual owned collection. All existing independent packet/DNS/Ethernet/IPv6 gates also pass. The [13-record archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-source-ci-45523652575-archive.json) verifies raw bytes, source hashes against immutable b2fdeef and complete cleanup. Earlier failed runs retain their failed verdicts.
- Current source-plan portable regressions now verify complete, unmodified accepted runc/gVisor tables with actual allocation/descriptor/ownership, rather than a historical rule-only graph. They preserve counter/handle independence and reject missing/reordered rules, dormant/foreign tables, changed MAC/ND option bits/flag masks/code, altered dispatch/verdicts and extra effects. Failed-run raw archives remain retained.
- The private destination increment observes bounded native host addresses and existing DNS listeners internally, binds administrator exceptions/control addresses once in known quarantine, and retains a generation-owned complete descriptor/digest. Original prerouting and final input/forward hooks enforce protected-before-exception ordering ahead of mutable user/operator permissions. DNS refuses protected native addresses before staging and rechecks all required guards before answer publication. Scope changes, replacement and altered actual rules refuse confirmation/renewal. Restart adopts the exact immutable descriptor; owned tables are atomically collected only after actual bridge absence. Production driver/journal/capability integration remains unavailable.
- Initial destination packet runs fail actual gateway DNS admission despite successful native readback and direct/DNAT refusal controls. [Initial failure](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-destination-component-initial-runc-windows-docker.json), [scoped counter diagnostic](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-destination-component-dns-diagnostic-runc-windows-docker.json) and [owned-flow trace](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-destination-dns-nat-trace-initial-windows-docker.json) retain complete cleanup. NAT lookup priorities do not interpose separate filter hooks inside the fixed protocol NAT operation. The corrected graph checks the original destination before conntrack/NAT, final destinations at input/forward, and preserves only the owned DNS and direct neighbor infrastructure paths. A malformed predicate regression also caught and removed a JSON-indexing panic in symbolic ND normalization.
- The [current empty-bridge native prerequisite](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-destination-plan-native-current-windows-docker.json) passes exact-stdin installation, full Rust readback and actual table/helper/bridge collection. The [12-group focused diagnostic](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-destination-dns-nat-trace-current-windows-docker.json) confirms real gateway DNS redirect and controlled tracing. The [57-group actual local runc destination component](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-destination-component-runc-windows-docker.json) passes protected/private existing/new flows, pre/post-DNAT metadata/control/private targets, IPv4/IPv6 TCP/UDP exceptions, exact DNS infrastructure and upstream-derived address-free refusal without source credits, user default-deny precedence, host/rule drift refusal, restart and owned collection. All 45 recorded source fingerprints match; all 13 post-floor DNS observations finish within 1.16 seconds without increasing client timeouts. This explicit Desktop component gate omits bridge source/Ethernet enforcement and does not replace the new full runc/gVisor CI destination gate. Strict format/clippy, all 131 Windows/145 Linux Rust tests and musl builds pass. Evidence-byte attributes preserve local recorded hashes.
- [Destination-increment cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-destination-cleanup-windows.json) verifies all eight local attempt records, current source fingerprints, actual absence of all owned packet tables across those attempts, empty task container/network/volume inventories, both disposable image tags and three superseded agent identities. The exact temporary diagnostic script is hash-verified and collected; its source and traces remain in evidence. The current trusted agent and useful caches remain. Previously policy-blocked scratch removal is not retried. Full composed destination CI, production M3 integration and M4-M6 remain required.
- Destination increment 6819b46 passes [portable CI 45533899002](https://github.com/mark0-cn/GoldenHoop/actions/runs/45533899002) and [complete network CI 45533898719](https://github.com/mark0-cn/GoldenHoop/actions/runs/45533898719). Actual runc/gVisor each pass all 69 composed destination and 54 source groups, plus existing independent IPv4/DNS/Ethernet/IPv6 and host gates. All 15 raw records under [evidence/ci-45533898719](https://github.com/mark0-cn/GoldenHoop/tree/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45533898719) confirm complete cleanup; the [archive manifest](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-destination-ci-45533898719-archive.json) verifies original bytes and source hashes against immutable 6819b46. Runtime/client/S3 regressions are checked separately; the packet boundary does not establish production provisioning or full M3 completion.
- Schema 6 now persists planned root network/bridge names before any provider write, installation/sandbox/generation identity, provisioning and collection tokens, immutable provider/native/source/destination bindings, and append-only revision snapshots. Fresh complete absence and settled/fenced provisioning are required for collection; generic sandbox cleanup cannot bypass an outstanding network record. Late owned residue reopens Unknown cleanup and root quota charging without changing terminal business operations or prior journal snapshots. Initial running/isolated-child allocation is explicitly refused until its integration is implemented. No production network capability is added.
- [Allocator metadata validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-allocation-validation-windows.json) passes strict formatting, warnings-denied clippy, all 137 Windows/151 Linux Rust tests and musl builds. Six real file-database groups verify crash/close/reopen intent, immutable/colliding identities and rollback, fresh complete collection with settled provisioning, cancellation/late binding, retained journal history and quota recovery after residue, schema-5 migration and explicit running/isolated-child refusal. Provider/kernel observations in these database tests are synthetic. The [21-group actual API/worker/client regression](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-allocation-api-runc-windows-docker.json) passes existing lifecycle/commands/files, actual process restarts and expiry, shell/PTY, isolated sessions, artifacts and all four client forms; all 166 source fingerprints match. This regression verifies schema-6 compatibility and does not claim a production egress allocator.
- [Allocator-increment cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-allocation-cleanup-windows.json) confirms the actual test installation has no containers/networks/volumes, its temporary directory was removed, GoldenHoop service processes are absent, both superseded agent identities are absent and prior disposable controller/fixture tags remain absent. Current source, validation/raw CI evidence, the trusted current agent and useful caches remain. Previously policy-blocked scratch deletion is not retried. Production allocator/controller and policy recovery, hierarchy integration, credentials/keys/audit and M4-M6 remain required.
- Allocation-journal commit 1e90f7e passes [portable CI 45537889395](https://github.com/mark0-cn/GoldenHoop/actions/runs/45537889395), [runtime/client CI 45537889248](https://github.com/mark0-cn/GoldenHoop/actions/runs/45537889248), [S3-compatible CI 45537889251](https://github.com/mark0-cn/GoldenHoop/actions/runs/45537889251) and [network CI 45537889266](https://github.com/mark0-cn/GoldenHoop/actions/runs/45537889266). Each actual runtime retains 69 composed destination and 54 source groups. The complete 15-record [network archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-allocation-ci-45537889266-archive.json) verifies original bytes, immutable 1e90f7e source hashes and actual scoped cleanup. The journal remains private metadata until production orchestration is integrated.
- The separate Rust owned bridge provider shares bounded versioned NetworkIdentity with the journal, requires Linux x86_64 Docker API 1.53+, and separates fresh dispatch, owned lookup/recovery and empty-network collection. Canonical IDs, complete ownership labels, exact local bridge flags/options and native dual-stack IPAM must match. Full inspection must contain an actual endpoint map; failed inspection/list omission cannot establish absence. Live endpoints, foreign scope/identity, duplicate creation and expired dispatch refuse. Removal confirms provider name/ID absence while preserving the independent kernel/journal gate. It attaches no user workload or policy permission.
- The [seven-group actual local provider/journal contract](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-provider-current-windows-docker.json) passes controlled exit 75 after successful create before binding, discarded creator output with actual file-database recovery, independent network ID/creation-time/native-index continuity, seven negative scope/ownership/creation checks, actual zero-capability diagnostic endpoint collection refusal, separate provider versus native cleanup, and journal completion only after settled creation plus fresh actual absence. All 105 source fingerprints match. Its fault is consumer-process loss after a completed create call, not an injected TCP outage. The [initial](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-provider-initial-windows-docker.json) and [intermediate](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-provider-windows-docker.json) successful attempts remain retained. Timeout paths retain pending recovery state in the harness; that failure path and actual creation-timeout settlement remain unverified.
- [Provider validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-provider-validation-windows.json) passes strict format/clippy, all 140 Windows/154 Linux tests and musl builds. Three new portable groups check shared planned identity and complete native network observations/mutations without assuming endpoint absence. [Scoped cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-provider-cleanup-windows.json) rechecks all three actual attempts, final owned provider/kernel absence, temporary directories, disposable fixture/controller tags and the superseded agent identity; current source, raw evidence, trusted agent and useful caches remain. Hosted provider CI is added as an independent host prerequisite. Production source/destination/controller binding, safe host-address drift across simultaneous allocations, policy/deadline recovery, isolated-child integration, credentials/keys/audit and M4-M6 remain required; no NetworkPolicy capability is added.

- Bridge-provider commit 87ef8f2 passes [portable CI 45544639839](https://github.com/mark0-cn/GoldenHoop/actions/runs/45544639839) and [S3-compatible CI 45544639975](https://github.com/mark0-cn/GoldenHoop/actions/runs/45544639975). The [16-record network archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-provider-ci-45544640108-archive.json) verifies original bytes, 121 immutable source files and complete cleanup. Both actual runtimes pass all 69 destination/54 source groups, but the new host provider step fails before creation because the earlier prerequisite removed its required fixture image. The workflow now keeps that fixture until its last consumer, where verified collection occurs. Run 45544640108 remains failed. The separate [20-record runtime archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-provider-runtime-ci-45544639819-archive.json) verifies original bytes, 176 immutable source files and complete cleanup. Full runc API passes 28 groups; gVisor API fails after 21 groups when a Go context cannot establish IPC within its existing startup deadline. All preceding native gVisor groups pass, but runtime run 45544639819 remains failed; its cause is not established.
- Destination version 2 checks the kernel's current destination local-route classification before private exceptions, preserving the initial host/control pins and exact DNS/neighbor infrastructure. Unrelated host addresses no longer invalidate a healthy allocation's digest/revision. DNS checks current bounded native host addresses before staging and again before source-credit acknowledgement. Historical version-1 descriptors remain recognizable for owned collection but cannot confirm current enforcement. Five portable packet-plan groups include the complete actual v2 capture, missing/ingress-limited/reordered FIB refusal and legacy collection-only recognition.
- The [62-group actual local destination component](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-destination-local-route-component-runc-windows-docker.json) passes with all 48 source fingerprints matching and complete cleanup. It independently creates/collects a second owned dual-stack bridge while the first allocation keeps its digest, lease, TCP and DNS; adds task-owned host IPv4/IPv6 addresses inside an existing administrator private exception; verifies live exact-address nonce services using UID/GID 1000, zero capabilities and no-new-privileges; and observes dedicated local-route drop-counter deltas for direct and post-DNAT requests in both families. Actual upstream A/AAAA host answers are refused without source credit, then receive normal private-exception DNS credit after exact listener/address collection. The [first attempt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-destination-local-route-component-initial-runc-windows-docker.json) retains its successful refusal controls but fails a test-helper success assertion that expected only the standard receiver address. Its cleanup is complete. Correcting the assertion changes no production behavior. This explicit Desktop component gate omits bridge source/Ethernet enforcement and cannot replace full runc/gVisor CI or production integration.

- Current [Windows validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-destination-local-route-validation-windows.json) passes formatting, warnings-denied clippy and all 142 Rust tests; the [current Linux build](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-destination-local-route-linux-build.json) passes the same gates, all 156 Rust tests and both musl executables. An [earlier build failure](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-destination-local-route-linux-build-initial.json) runs new tests against reused version-1 library artifacts. Refreshing workspace input mtimes before Cargo's shared-target-cache checks makes actual v2/legacy readback tests pass; cached dependency artifacts remain useful. The first successful validation records are retained separately before the historical fixture was normalized to repository LF. Full actual observations in both portable fixtures still match their original raw evidence and recorded digests.
- The [final native prerequisite](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-destination-local-route-native-current-windows-docker.json) passes full current Rust installation/readback and actual owned collection. The [seven-group current provider regression](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-destination-local-route-provider-runc-windows-docker.json) passes real create/process-loss/file-database recovery, endpoint collection refusal, fresh native absence and journal completion; the final consumer also removes the disposable fixture image. All 105 source fingerprints match. [Final cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-destination-local-route-cleanup-windows.json) rechecks all five attempts, ten actual bridge names, temporary host addresses, all associated owned packet-table names and positive container/network/volume inventories; disposable fixture/controller tags and seven superseded image identities are absent. The provider temporary-directory inventory is empty. Current source, raw evidence, trusted agent and useful caches remain; previously policy-blocked scratch is not retried. Expanded composed runc/gVisor CI, the Go startup failure investigation, production M3 orchestration/credentials/keys/audit, isolated-child networking and M4-M6 remain required. NetworkPolicy and SecretInjection are not advertised.

- Exact staged-byte verification found one inherited source-capture fixture whose working copy had CRLF while its index had LF. The [alignment record](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-destination-local-route-source-alignment-windows.json) proves the only difference was line endings and restores the exact existing index bytes. The before-alignment validation records remain retained. Current Windows/Linux strict gates are rerun against the aligned inputs, with 142/156 passing tests and both musl builds; current validation fingerprints match staged bytes. A final positive inventory recheck confirms the five attempts and disposable image tags remain absent after that build, and retains only the current trusted agent handle plus useful caches.

- Schema 7 adds a separate immutable native network/index checkpoint before any privileged alias or packet installation. It remains Provisioning with no complete source/DNS binding, packet confirmation or lease. First writes refuse cancellation/expiry/dispatched runtime handles and foreign/live-colliding identities; a complete binding must match the recorded network and exact index. Identical replays change no revision. Collection retains native provenance and invalidates provisioning tokens; its settled condition covers all eventual external provisioning writes. Existing schema-6 complete bindings derive native identity on read, with current/history bytes preserved. Ten real file-database groups, using synthetic provider/kernel inputs, pass these invariants and older-schema upgrades.
- [Current Windows validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-validation-windows.json) passes strict format/clippy, all 146 tests and all binary/example builds; [Linux validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-linux-build.json) passes strict checks, all 160 tests and both musl executables. The [eight-group actual provider contract](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-provider-runc-windows-docker.json) passes actual exits 75 after provider creation and 76 after committed native identity, independent file-database/actual-index recovery, no creation replay or premature source/packet confirmation, live endpoint collection refusal and independent provider/kernel absence before journal completion. All 106 source fingerprints match and cleanup is complete. The [21-group actual API/client regression](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-api-runc-windows-docker.json) also passes with all 171 fingerprints matching and actual resource/private-directory collection. Neither gate publishes NetworkPolicy.
- The provider failure harness now captures bounded full owned inspections, actual native state and journal snapshots before collection. Its [intentional failure control](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-failure-observability-runc-windows-docker.json) remains failed by design, with diagnostic capture and cleanup both verified. An [earlier attempt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-failure-observability-initial-runc-windows-docker.json) retains a real cleanup-unknown Windows sharing violation from a read-only SQLite connection. Context managers commit/rollback but do not close connections; all three paths now explicitly close. [Scoped cleanup recovery](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-failure-cleanup-recovery-windows.json) verifies the residual database installation/generation and removes that exact owned directory after the failed process exits. Previous policy-blocked scratch is untouched.

- Destination-floor commit ba8a862 passes [portable CI 45550041524](https://github.com/mark0-cn/GoldenHoop/actions/runs/45550041524) and [S3-compatible CI 45550041595](https://github.com/mark0-cn/GoldenHoop/actions/runs/45550041595). The [16-record network archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-prior-ci-45550041538-archive.json) verifies immutable sources and original bytes. Each actual runtime passes 74 composed destination and 54 source groups with complete collection, but the host provider refuses scope confirmation. Its scoped provider/kernel inventories are empty; unconfirmed creation settlement and retained private recovery state keep its cleanup Unknown and the overall run failed. Original full provider inspection was not captured; current failure diagnostics retain it before collection.
- The failed CI plan itself reveals an unavoidable exact-text mismatch: `fd4c:9f22:0b15:1::/64` cannot equal the parsed/canonical `fd4c:9f22:b15:1::/64`. The [actual baseline regression](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-subnet-initial-regression-windows.json) fails one Rust test with precisely those values. The fixed generator formats a typed IPv6 address; independent CI/digest vectors verify identical numeric prefix bits and canonical text in either digest hextet. Identity digests, /64 scope and strict provider ownership/topology checks are unchanged. The actual harness now requires a leading-zero vector selected before reservation, so this case cannot disappear by chance in future backend runs.

- The [current actual eight-group canonical-prefix provider test](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-canonical-provider-runc-windows-docker.json) passes with a deliberately selected prefix containing zeros in both digest hextets: padded `fdd8:0eaf:09aa:1::/64`, canonical `fdd8:eaf:9aa:1::/64`. Actual Docker/native observations, both controlled exits, independent recovery, immutable native checkpoint, negative ownership/deadline/live-endpoint controls and complete collection pass. The [intentional failure control](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-canonical-failure-observability-runc-windows-docker.json) retains a real complete canonical inspection before verified failure-path cleanup. Current [Windows gates](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-canonical-validation-windows.json) pass strict checks, 147 tests and all executable/example builds; [Linux gates](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-canonical-linux-build.json) pass strict checks, 161 tests and both musl builds. Earlier pre-fix validation records remain unchanged as history.
- The [20-record runtime archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-prior-runtime-ci-45550041547-archive.json) verifies original bytes and 176 immutable source files for ba8a862. Full runc API passes all 28 groups and all preceding actual native groups pass on both runtimes. gVisor API again fails after 21 groups when Go is started alongside retained other-language contexts and fails to establish IPC within the existing startup deadline. Cleanup is complete. This repeated failure remains unresolved; no timeout, success condition or runtime was weakened for these native-network changes.

- The [current canonical-prefix API/client regression](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-canonical-api-runc-windows-docker.json) passes all 21 actual groups with 171 current source fingerprints and complete resource/private-directory cleanup. [Final canonical-increment cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-canonical-cleanup-windows.json) rechecks seven local attempts, five actual bridge names, all associated owned packet tables, exact restored-directory absence and positive scoped container/network/volume inventories. Disposable fixture/controller tags, the superseded agent identity and all native-provider temporary directories are absent. Current source, raw evidence, the trusted agent and useful caches remain; previously policy-blocked scratch is not retried. Current provider/failure controls each match 106 source fingerprints. Full hosted provider acceptance, the repeated gVisor Go failure, production M3 integration/credentials/keys/audit and M4-M6 remain outstanding; no new runtime/policy capability is advertised.

- Native/canonical commit de7010d passes [portable CI 45555651419](https://github.com/mark0-cn/GoldenHoop/actions/runs/45555651419) and the complete [network run 45555651545](https://github.com/mark0-cn/GoldenHoop/actions/runs/45555651545). The [16-record archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-ci-45555651545-archive.json) verifies original bytes and 123 immutable source files. The actual host provider passes all eight forced-leading-zero/native-checkpoint groups; both actual runtimes pass 74 destination/54 source groups plus all earlier packet/DNS/Ethernet/IPv6 gates. All 16 records confirm complete collection. This establishes the private primitives, not production controller/driver orchestration or M3 completion.
- Repeated gVisor mixed-language Go startup failures lacked observations during initialization. An opt-in API harness now records actual runtime/image identity, Docker CPU/memory/PID limits and bounded, timestamped live resource samples while waiting for each initial mixed-language context. Diagnostic errors remain observations; original readiness/deadline/failure checks are unchanged. No production code, resource limit, runtime or timeout is changed. The runc/gVisor/S3 CI gates opt in. New API evidence is written as explicit UTF-8/LF bytes.
- The [seven-group actual local startup-observation gate](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-context-startup-observability-runc-windows-docker.json) passes all six advertised languages, retained state across actual service restarts and existing cancellation/loss/expiry controls, with all 155 source fingerprints matching. All six observations confirm the actual 1-CPU/1-GiB/256-task runc boundary and contain actual metrics without diagnostic error. Go reaches Ready in 10.673 seconds; sampled mixed-sandbox memory peaks at 449748992 bytes. This runc observation does not establish the cause of the gVisor failures. [Validation and collection](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-context-startup-observability-validation-windows.json) rechecks scoped container/network/volume absence and temporary-state removal. The disposable language fixture remains in use for immediate cache validation. Full gVisor startup observations remain pending; no failure is relabelled a pass.

- Native-checkpoint commit de7010d passes [S3-compatible CI 45555651523](https://github.com/mark0-cn/GoldenHoop/actions/runs/45555651523), including all 31 actual S3 API/client groups. The [two-record S3 archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-runtime-ci-45555651523-archive.json) verifies all 171 unique immutable source files. In [runtime CI 45555651563](https://github.com/mark0-cn/GoldenHoop/actions/runs/45555651563), gVisor passes all 28 API/client groups, all 18 private language groups and its native gates, with complete cleanup. The [17-record runtime archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-runtime-ci-45555651563-archive.json) verifies 177 unique immutable source files. The overall runtime run remains failed: runc receives HTTP 429 from Maven Central while building the disposable language dependency; its later language/probe/API steps are skipped. This intermittent gVisor pass does not resolve the preceding Go startup failures.
- The disposable language recipe now exports only its public Maven repository and optionally restores it through a named build context. Both CI workflows restore and save this dependency cache before runtime testing; pinned sources, dependency versions and runtime assertions are unchanged. The [actual cold build](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-language-maven-cache-cold-build-windows.json) starts without a Maven repository and succeeds in 223.953 seconds. The [isolated offline proof](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-language-maven-cache-offline-build-windows.json) uses the verified prebuilt system toolchain, an initially absent repository, a read-only seed, Maven --offline and RUN networking disabled; it succeeds in 58.281 seconds and exports the identical 48844800-byte archive. The full six-language image builds from that seed. The [first offline attempt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-language-maven-cache-offline-build-initial-windows.json) fails before Maven when the system-package stage also has no network; its empty task directory is collected before the isolated proof. The [old cache-mount export attempt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-language-maven-cache-export-windows.json) confirms that builder-local mount has no repository and is not counted as cache evidence. [Actionlint validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-language-maven-cache-workflow-validation-windows.json) passes both changed workflows.
- The [seven-group actual API regression from the offline-built fixture](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-language-maven-cache-api-runc-windows-docker.json) passes all six advertised languages, retained interpreter state across service restarts, cancellation/failure/expiry and runtime-loss collection. All 155 recorded source files match current bytes. [Scoped cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-language-maven-cache-cleanup-windows.json) confirms container/network/volume and temporary-state absence, removes the duplicate proof archive/directory and temporary toolchain image, and verifies the superseded fixture is already absent. The useful public seed and the current language fixture remain for immediate Go startup observation validation. In the next [gVisor private-language failure](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-go-startup-private-ci-45558988817-failure.json), 15 other-language groups pass but Go again misses the existing 20-second IPC deadline, with complete cleanup and all 148 immutable source hashes verified. No root cause or resolved Go regression is claimed. No Rust production source, capability, timeout or resource ceiling changes in this cache increment.

- Startup-observation commit 1563d5e passes [portable CI 45558988943](https://github.com/mark0-cn/GoldenHoop/actions/runs/45558988943), [S3 CI 45558988782](https://github.com/mark0-cn/GoldenHoop/actions/runs/45558988782) and [network CI 45558988775](https://github.com/mark0-cn/GoldenHoop/actions/runs/45558988775). The [network archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-ci-45558988775-archive.json) retains 16 records with all 123 immutable source files verified; the actual provider passes eight groups and each runtime passes 74 destination/54 source groups. The [runtime archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-runtime-ci-45558988817-archive.json) retains 18 records, with all 177 immutable source files verified. Runc passes all 28 API/client groups; gVisor passes 15 other-language groups then fails standalone Go IPC startup at the existing 20-second deadline, so its later language probe/API are skipped. The [S3 archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-runtime-ci-45558988782-archive.json) verifies all 171 immutable sources and both records, including all 31 API/client groups. Every archived cleanup is Complete; the overall runtime result remains failed.
- The actual [public Maven cache CI observation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-language-maven-cache-ci-d6b670a.json) verifies successful language-fixture builds on both d6b670a runtime jobs, a successful explicit cache save, another save skipped by the exact-hit condition, and an actual repository dependency-cache entry. It accepts those dependency steps only; runtime results remain separate.
- Private Go startup diagnostics now opt in to bounded, owned-container process/cgroup sampling before terminal-state assertions, including failures. The absolute 35-second harness wait and 20-second agent IPC deadline are unchanged. The [actual three-group baseline](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-go-startup-private-observation-runc-windows-docker.json) passes state/replay/error, cancellation and deadline descendant collection while observing go/compile processes before readiness. Three fresh private-HOME contexts reach Ready in 8.691284, 8.366844 and 8.538103 seconds.
- The disposable Go toolchain now preinstalls its pinned public standard-library archives, with the documented installgoroot option enabled only in the Go kernelspec. The archives use the existing read-only toolchain tree; context HOME, writable caches, compiler scratch, UIDs, credentials and resource limits are unchanged. The [actual fixture build](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-go-standard-archives-build-windows.json) passes using the offline public Maven seed. The [three current Go groups](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-go-standard-archives-runc-windows-docker.json) pass the same assertions and reach Ready in 0.082179, 0.021024 and 0.022210 seconds; discrete startup snapshots contain gophernotes only. The [comparison](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-go-standard-archives-comparison-windows.json) verifies identical actual runtime/resource/isolation boundaries, all original report hashes, and the two pre-change fixture sources against immutable d6b670a. All other baseline sources match the current observer implementation. This establishes the local cold standard-library compilation cost and improvement; new actual gVisor evidence remains required before claiming that regression resolved.
- The [seven-group current API regression](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-go-standard-archives-api-runc-windows-docker.json) passes six-language retained state across service restarts and existing cancellation/failure/loss/expiry gates, with all 155 current source fingerprints matching. Current private Go evidence matches all 148 source fingerprints. [Workflow validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-go-startup-private-observation-workflow-validation-windows.json) passes actionlint and changed Python sources compile in memory without creating bytecode. [Final cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-go-standard-archives-cleanup-windows.json) confirms all nine scoped container/network/volume inventories are empty, API private state is removed, and both disposable language-image identities are absent. Source, the trusted agent, useful dependency/build caches, verified tools and raw evidence remain. Rust production source, advertised capabilities, startup budgets and resource ceilings do not change in this increment. Production M3 composition and M4-M6 remain required.

- The private Rust worker/controller transport foundation now shares the exact command DTO with the Linux manager, bounds serialization and responses to 256 KiB and permits one correlated request at a time. Before the first I/O await it fences the channel; cancellation after a partial/full write, timeout, EOF, malformed/oversized/mismatched replies and extra buffered frames retain that fence and refuse all later calls, including renewals. It performs no replay. A local size/deadline refusal writes nothing; a matching remote error remains an observation that can follow an external write. Reply contents still require journal/native binding validation. Production controller launch, worker binding/quarantine recovery, lease scheduling and capability publication remain required.
- The [initial portable regression](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-controller-transport-unit-variant-initial-windows.json) confirms that the former Serde unit inspect variant accepts an unexpected revision despite enum-level deny-unknown fields. Install/inspect now use empty struct variants: valid wire objects remain identical while extra fields are refused. Seven portable groups exercise actual async duplex framing, duplicates/mismatches/extra frames, bounded input/output, EOF, withheld replies, partial/full write cancellation, renewal refusal and local no-write/sequence preservation. An eighth Linux group launches the actual controller executable over private pipes with cleared environment, observes inspect/renew refusal before Open, then confirms successful process exit after EOF. It creates no allocation or packet state.
- [Windows strict gates](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-controller-transport-validation-windows.json) pass format, warnings-denied clippy, all 154 workspace tests and all binary/example builds. [Linux strict gates](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-controller-transport-linux-build.json) pass the same checks, all 169 tests, both musl executables and the trusted agent/host/fixture image builds. The [62-group actual runc component](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-controller-transport-component-runc-windows-docker.json) passes current shared-manager command handling, real packet/DNS/lease/loss/recovery/local-route tests, with all 50 source fingerprints matching and complete cleanup. This explicit Desktop component omits bridge source/Ethernet enforcement and does not replace full composed runc/gVisor acceptance.
- The [21-group actual API/client regression](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-controller-transport-api-runc-windows-docker.json) passes current worker/driver recovery, schema-7 persistence, hierarchical allocation/collection, diagnostics, interactive sessions, artifacts and Rust/Python sync/async/CLI loops. [Final cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-controller-transport-cleanup-windows.json) verifies every validation source fingerprint, all six scoped container/network/volume inventories and API private-state removal. A fresh owned host-net audit confirms four actual bridge names and four observed packet-table scopes are absent, then confirms its own container collection. The disposable host/fixture image tags and fixture identity are absent; the superseded agent is absent and only the new trusted agent plus useful source/caches/tools/evidence remain. Full hosted acceptance and production M3 orchestration/credentials/keys/audit/isolated networking, followed by M4-M6, remain required. NetworkPolicy and SecretInjection stay unadvertised.

- The [actual Go fixture CI observation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-go-standard-archives-ci-45564530615.json) verifies immutable 1b7ea81 raw artifacts. Both runc and gVisor pass all 18 private language groups; three fresh gVisor Go contexts reach Ready in 0.033058, 0.031108 and 0.031438 seconds and its mixed-sandbox Go context in 0.208087 seconds, at the unchanged 1-CPU/1-GiB/256-task boundary and 20-second agent deadline. The complete gVisor API/client suite passes all 28 groups. The [20-record archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-runtime-ci-45564530615-archive.json) verifies all 177 immutable source files and complete cleanup. The overall runtime run remains failed: runc passes 25 groups, including all mixed-language state, then [a separate parent-loss close operation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-isolated-parent-loss-ci-45564530615-failure.json) misses the unchanged 25-second operation-wait deadline.
- Source inspection found an independent durable recovery gap consistent with that failure: the worker persists terminal Complete cleanup before a separate lifecycle acknowledgement, while the old work selector excludes collected sandboxes with only pending operations. A worker loss between those writes can therefore strand the original termination operation. The [actual file-database baseline](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-termination-ack-recovery-initial-windows.json) reproduces the omission against immutable 96b95e1 store code, with stores and temporary files closed/collected even on its expected assertion failure. Its native absence input is synthetic. The original CI has no database snapshot, so this does not establish its sole internal cause.
- The work query now includes pending/running create, pause, resume and terminate acknowledgements after collection. A real file close/reopen regression verifies the old operation and repeated-delete identity remain queued, preserves Failed/Complete state and an absent runtime handle, then confirms the original operation succeeds and leaves the queue. The existing context-work test now settles its independent lifecycle acknowledgement before proving that uncollected contexts alone retain work. No schema migration, native recreation, deadline extension or capability change is introduced.
- Operation-wait failures now retain the last public result and bounded read-only SQLite lifecycle observations before cleanup, with explicit connection closure. The [actual stopped-worker control](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-termination-ack-recovery-timeout-control-windows.json) deliberately observes a pending termination for 25.078 seconds, verifies the read-only diagnostic and live native container, resumes the worker and confirms the same operation succeeds. It is an intentional failure-path control, not an API regression pass. The [first control attempt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-termination-ack-recovery-timeout-control-initial-windows.json) already captures correct closed SQLite observations but fails a helper comparison between shortened and canonical container IDs; its cleanup is Complete. Correcting that comparison changes no production behavior.
- [Windows validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-termination-ack-recovery-validation-windows.json) passes strict format/clippy, all 155 tests and all binary/example builds; [Linux validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-termination-ack-recovery-linux-build.json) passes strict checks, all 170 tests and both musl builds. The [actual API/client regression](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-termination-ack-recovery-api-runc-windows-docker.json) passes all 21 groups, including parent loss, post-restart closure and all four clients, with all 173 source fingerprints matching. The [actual native-provider regression](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-ack-recovery-provider-runc-windows-docker.json) passes eight leading-zero/native-checkpoint/recovery/collection groups with all 108 source fingerprints matching. [Final cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-termination-ack-recovery-cleanup-windows.json) rechecks all 12 installation-scoped inventories, both control directories, API/provider private state, the native bridge and four table scopes, plus audit-container collection. Disposable host/fixture images and the superseded agent are absent; source, the current trusted agent, useful caches/tools and evidence remain.
- A separate [96b95e1 S3-job Rust-build failure](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-isolated-fixture-ci-45567841125-failure.json) occurs in the older hierarchy file-database fixture while creating a child beneath a one-second parent deadline. The job never reaches S3 API execution and is not accepted as a pass. Its fixture timing remains a separate follow-up. Current lifecycle recovery and full hosted M3 acceptance remain distinct gates; production network composition, credentials, scoped keys, audit, isolated networking and M4-M6 remain required.

- The separate hierarchy fixture timing failure is now corrected in test code. Parent/child setup uses a normal deadline; after asserting deadline clamping, an explicitly closed SQLite transaction supplies expired fixture snapshots by shifting created/observed/expiry times together. The effective-desired expiry assertion remains mandatory, while the one-second setup race and 1100-ms sleep are removed. This is synthetic deadline data, not a native wall-clock expiry result. Production time, immutable expiry handling and real TTL gates are unchanged.
- [Current Windows gates](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-isolated-expiry-fixture-validation-windows.json) pass strict format/clippy, all 155 tests and binary/example builds. [Current Linux gates](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-isolated-expiry-fixture-linux-validation.json) pass strict checks, all 170 tests and both musl builds using a cache-only build target, with no image export. [Source/binary identity](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-isolated-expiry-fixture-source-identity-windows.json) verifies all 115 recorded production/API/SDK/image-source files and all three actual API/client binaries remain identical to verified 205e08f; its actual API/provider evidence remains attributable to that unchanged production. [Cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-isolated-expiry-fixture-cleanup-windows.json) confirms all 12 prior installation inventories remain empty, fixture file connections/directories are collected by the passing tests, disposable tags remain absent and the exact trusted agent is unchanged. Only useful source/caches/tools/evidence remain. Full current hosted acceptance and the remaining M3-M6 objective are still required.

- The private host controller now implements Rust native bridge ownership binding after the caller's persisted native checkpoint. It validates shared allocation identity, the derived bridge name, physical index, non-nil dispatch token and immutable live expiry, then requires NET_ADMIN-only authority and no-new-privileges. Under physical/allocation locks, it refuses foreign aliases, changes only the indexed alias through direct route netlink, verifies a bounded matching kernel acknowledgement and reads back the actual identity/alias before success. Identical replay does not rewrite; an active manager excludes binding. The command does not authenticate a journal, grant packets or complete production controller/workload integration. Cancellation still requires controller settlement before collection.
- The [13-group actual native contract](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-alias-provider-runc-windows-docker.json) passes all eight provider/checkpoint/recovery groups plus capability/identity refusal, unchanged foreign/newline aliases, real Rust alias write and independent link readback, replay and same/separate-controller exclusion. Its 113 source fingerprints match; the bridge, controller/audit containers, provider and private database are collected, and no packet tables are created. [Windows gates](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-native-bridge-binding-validation-windows.json) pass strict format/clippy, 157 tests and all binary/example builds; [Linux gates](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-native-bridge-binding-linux-build.json) pass strict checks, 174 tests and both musl executables. Additional portable plan and Linux request/acknowledgement cases cover malformed identities and bounded native parsing.
- The [actual network component regression](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-alias-component-runc-windows-docker.json) passes 62 groups and the [actual API/client regression](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-alias-api-runc-windows-docker.json) passes 21, including parent loss and repeated closure. Their recorded source fingerprints match. The [initial API invocation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-alias-api-initial-runc-windows-docker.json) used a nonexistent client filename and ran zero groups; its failure and Complete cleanup remain recorded. The corrected invocation uses the actual SDK and daemon executables. The [host prerequisite workflow](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-alias-workflow-validation-windows.json) now runs the combined 13-group contract and passes actionlint; full composed runc/gVisor packet gates remain mandatory.
- [Final scoped cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-alias-cleanup-windows.json) independently confirms five bridge and eight packet-table scopes absent, all nine installation/attempt inventories empty, audit/test container collection, private temporary state removal and disposable host/network fixture image absence. The superseded agent identity is absent. The exact new trusted agent, source, useful caches/tools and raw evidence remain. Production network orchestration, credential broker, scoped keys, audit, isolated networking and M4-M6 remain required; this increment does not advertise NetworkPolicy or SecretInjection.
- Previous commit f1ce958 passes [portable CI 45575040248](https://github.com/mark0-cn/GoldenHoop/actions/runs/45575040248), [runc/gVisor runtime CI 45575040126](https://github.com/mark0-cn/GoldenHoop/actions/runs/45575040126), [S3 CI 45575040154](https://github.com/mark0-cn/GoldenHoop/actions/runs/45575040154) and [network CI 45575040261](https://github.com/mark0-cn/GoldenHoop/actions/runs/45575040261). The [20-record runtime archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-runtime-ci-45575040126-archive.json) verifies 179 immutable sources: both runtimes pass 28 API and 18 private language groups, with complete cleanup. The [two-record S3 archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-runtime-ci-45575040154-archive.json) verifies 173 immutable sources and 31 API groups. The [16-record network archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-ci-45575040261-archive.json) verifies 125 immutable sources, the eight-group provider gate and each runtime's 74 composed destination/54 source groups. All 38 raw records report Passed and Complete cleanup. These are acceptance evidence for that immutable previous commit; hosted acceptance of the new alias-binding implementation remains a separate gate.

- The [trusted Rust controller provider](network-controller.md) now pins an administrator-supplied immutable local image, validates its defaults and complete actual container placement/privilege controls, creates the deterministic owned host controller, attaches private stdio before one-time start, and composes the existing bounded correlated client. Calls intersect the immutable sandbox expiry; foreign allocation/native plans refuse locally. Create/start attempts are fenced before writes, existing running/exited processes never restart, and close requires actual exit code zero. Explicit collection checks ownership and positive inventories/point absence; it does not attest native packet, bridge or journal collection. The caller's durable controller dispatch journal and production worker/driver composition remain required.
- The [current actual 20-group contract](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-controller-provider-runc-windows-docker.json) passes with 117 matching source fingerprints. It includes the 13 provider/native groups, actual creator process exit 77 after acknowledged creation, fresh observation of the exact unstarted container, independent image/namespace/capability/mount/environment inspection, a real native alias write through Rust Docker stdio, manager Open/Inspect, foreign-plan/ID and duplicate-start/create refusal, actual successful process exit and repeated owned collection. It publishes no workload or packet policy. The [initial successful capture](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-controller-provider-initial-runc-windows-docker.json) supplied the unmodified inspection fixture; its earlier source snapshot is retained separately.
- Four new portable groups cover mutable/malformed image refusal before daemon access, expired identity without new dispatch permission, the original actual inspection and ownership/privilege/placement mutations. The [first Windows](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-controller-validation-initial-windows.json) and [first Linux](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-controller-linux-initial-build.json) full attempts failed because this fixture incorrectly constructed a socket-dependent Docker client. Pure request/inspection functions now keep the metadata checks independent of daemon access; no assertion or runtime gate is skipped. [Final Windows validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-controller-validation-windows.json) passes strict format/clippy, 161 tests and all binary/example builds; [final Linux validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-controller-linux-build.json) passes strict checks, 178 tests and both musl executables. The [actual API/client regression](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-controller-api-runc-windows-docker.json) passes 21 groups with Complete cleanup.
- The [host prerequisite workflow](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-controller-workflow-validation-windows.json) passes actionlint and now runs the combined 20-group gate, with an always-run empty controller-role inventory and the existing full runc/gVisor packet jobs retained. [Final scoped cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-controller-cleanup-windows.json) confirms both provider attempts and the API installation empty across nine inventories, two native bridges and eight table scopes absent, private temporary state and audit containers collected, and disposable/superseded images removed or already absent. Source, raw evidence, useful caches/tools and the exact current trusted agent remain. Full M0-M6 remains active; production controller journaling, composed quarantine before workloads, recovery/renewals, hierarchy networking, credentials, scoped keys, audit and M4-M6 are incomplete.
- Previous alias-binding commit 294cee0 passes [portable CI 45580530252](https://github.com/mark0-cn/GoldenHoop/actions/runs/45580530252), [runc/gVisor runtime CI 45580530146](https://github.com/mark0-cn/GoldenHoop/actions/runs/45580530146), [S3 CI 45580530085](https://github.com/mark0-cn/GoldenHoop/actions/runs/45580530085) and [full network CI 45580530039](https://github.com/mark0-cn/GoldenHoop/actions/runs/45580530039). Its [16-record network archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-ci-45580530039-archive.json) verifies 130 immutable source files, all 13 native/provider groups and each runtime's 74 composed destination/54 source groups, with every raw record Passed and cleanup Complete. Hosted acceptance of the new controller provider remains a separate gate.

- The [schema-8 controller journal](controller-journal.md) adds immutable process epochs, pinned native/image plans, separate create/start/collection tokens, revisioned event snapshots, one live process epoch per sandbox and historical physical-ID uniqueness. Creating/Starting never authorizes redispatch, and an old collected epoch cannot be resurrected. Network collection atomically fences controllers; controller absence must be confirmed before network/sandbox cleanup can finish. Fresh matching residue revokes controller/network/sandbox cleanup in one transaction and retains work. Historical plans without a process UUID remain inspectable/collectible but cannot create/start. Schema 7 network payload/history bytes and existing identities survive migration unchanged.
- Seven new actual file-database groups cover restart/token/revision preservation, unknown creation and late acknowledgements during collection, fresh exact absence gates, replacement/foreign-token/physical-ID isolation, residue recovery, missing native/cancelled/expired dispatch refusal and byte-preserving schema-7 migration. Their native/provider inputs and shifted expiry fixture are synthetic. The old migration fixtures now remove the new tables before constructing their earlier schema versions. An additional portable legacy-plan group preserves unmodified actual inspection acceptance while refusing dispatch.
- The [23-group actual local contract](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-controller-journal-provider-runc-windows-docker.json) passes with 121 matching source fingerprints. Creator exit 77 leaves the complete plan/create token in the real file database before physical-ID acknowledgement; a fresh process records the original inspected ID. Exit 78 leaves Starting intent before a start request; repeated run/create remains refused despite actual Created state. Confirmed old collection permits a deliberate new UUID/name/physical ID. The new epoch performs the native alias write through Rust stdio, opens/inspects the manager, exits successfully and is collected. Both frozen plans, distinct dispatch tokens and all 13 event snapshots remain. No workload or packet permission is published, and recovery gets the image pin from the database.
- [Final Windows gates](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-controller-journal-validation-windows.json) pass strict format/clippy, 169 tests and all binary/example builds; [final Linux gates](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-controller-journal-linux-build.json) pass strict checks, 186 tests and both musl binaries. The [initial Windows attempt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-controller-journal-validation-initial-windows.json) fails in the existing DNS TCP/UDP paired-port allocation before protocol assertions. [Diagnostics](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-controller-journal-dns-fixture-windows.json) preserve the failure hash, immutable old fixture source, current differing exclusion ranges and a later successful probe; the original candidate ports are unknown. Distinct high loopback sampling now requires both real binds before the unchanged DNS assertions; all nine targeted DNS cases and both final complete gates pass. The [initial Linux 186-test build](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-controller-journal-linux-initial-build.json) is preserved as the preceding fixture snapshot.
- The [21-group actual API/client regression](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-controller-journal-api-runc-windows-docker.json) passes with Complete cleanup. [Workflow validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-controller-journal-workflow-validation-windows.json) passes actionlint, with the 23-group host prerequisite and existing full runc/gVisor packet gates retained. [Final scoped cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-controller-journal-cleanup-windows.json) rechecks six provider/API inventories, both controller instances, the native bridge and four table scopes, private directories/audit containers and disposable/superseded image identities. Source, useful caches/tools, raw evidence and the exact current trusted agent remain. Production worker orchestration, confirmed guards before workload publication, renewal/recovery/hierarchy, credentials, scoped keys, audit and M4-M6 are still required; NetworkPolicy/SecretInjection remain unadvertised.
- Previous provider commit 30141b7 passes [portable CI 45586388837](https://github.com/mark0-cn/GoldenHoop/actions/runs/45586388837), [runc/gVisor runtime CI 45586389385](https://github.com/mark0-cn/GoldenHoop/actions/runs/45586389385), [S3 CI 45586389230](https://github.com/mark0-cn/GoldenHoop/actions/runs/45586389230) and [full network CI 45586389708](https://github.com/mark0-cn/GoldenHoop/actions/runs/45586389708). The [16-record network archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-ci-45586389708-archive.json) verifies 134 immutable sources, its 20-group provider/stdio/collection prerequisite and each runtime's 74 destination/54 source groups, all Passed with Complete cleanup. Hosted acceptance of the new journal implementation is a separate pending gate.

- The production Rust worker now integrates [terminal owned-network recovery](worker-network-recovery.md) before sandbox CleanupComplete. An owned-network journal fences the none-network creation path, atomically begins collection, settles the original pinned controller, removes only the matching empty network and obtains a typed actual bridge/table absence receipt from a new collection-only controller. Unknown dispatched creation without a positively observed ID and missing native checkpoints remain pending rather than being inferred absent.
- Schema 9 freezes collection purpose and a separate 60-second dispatch/call deadline while preserving original sandbox expiry, allocation/provisioning identity and historical normal-plan serialization. Client and actual server permit only Open/Inspect/Remove in collection mode. Separate 128-epoch enforcement/collection budgets reserve capacity for cleanup. Two new file-database groups verify post-expiry dispatch invariants and byte-preserving schema-8 upgrade with synthetic timing inputs; a new Docker plan group checks bounded deadlines. The actual Linux executable additionally refuses enforcement over real stdio.
- The [seven-group actual worker contract](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-worker-recovery-runc-windows-docker.json) waits for real wall-clock expiry with a live owned deny table left behind by a successfully exited producer. The production worker then collects both controller epochs, network and rules without extending user expiry. Independent native readbacks verify absence; bounded target-container creation events contain only the collection controller, and profile-only registration evidence keeps NetworkPolicy/SecretInjection absent. This is persisted recovery after a private producer exit, not production-worker crash injection or live network startup acceptance.
- The [controlled failure experiment](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-worker-recovery-controlled-failure-cleanup-windows-docker.json) intentionally remains Failed after an injected harness exception with the owned quarantine still installed. Its failure cleanup is Complete: verified empty-bridge removal, actual collection-only manager receipt, independent native absence and private-directory removal. This record proves the harness failure cleanup path, not another production-worker pass.
- [Windows gates](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-worker-recovery-validation-windows.json) pass strict format/clippy, all 172 tests and all binary/example builds. [Linux gates](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-worker-recovery-linux-build.json) pass strict checks, all 190 tests and both musl executables. The [23-group controller/provider regression](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-worker-recovery-provider-runc-windows-docker.json) and [21-group API/client regression](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-worker-recovery-api-runc-windows-docker.json) pass with Complete cleanup. [Workflow validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-worker-recovery-workflow-validation-windows.json) passes actionlint; the host CI adds the actual production recovery gate after the existing provider gate, retaining the full runc/gVisor packet suites. Hosted acceptance of this new worker integration is pending.
- [Final scoped cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-worker-recovery-cleanup-windows.json) verifies all 12 installation-scoped inventories across the successful provider/worker/API and controlled-failure attempts, five exact controller IDs, three bridges and 12 table scopes absent. Task-created private directories, both disposable image tags and the superseded trusted-agent image are collected. Source, useful caches/tools, evidence and the current trusted agent remain. The [initial audit](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-worker-recovery-cleanup-initial-windows.json) failed on capitalization of Docker's absent-object message after all inventories were already empty; the corrected final audit requires unsuccessful inspection plus full native readbacks. Live startup/guard/lease/hierarchy composition, credential broker, scoped keys, audit and M4-M6 remain required.
- Previous journal commit a168488 passes [portable CI 45594863775](https://github.com/mark0-cn/GoldenHoop/actions/runs/45594863775), [runc/gVisor runtime CI 45594863316](https://github.com/mark0-cn/GoldenHoop/actions/runs/45594863316), [S3 CI 45594863446](https://github.com/mark0-cn/GoldenHoop/actions/runs/45594863446) and [full network CI 45594863415](https://github.com/mark0-cn/GoldenHoop/actions/runs/45594863415). The [16-record network archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-ci-45594863415-archive.json) verifies 138 immutable source files, its 23-group durable provider prerequisite and each runtime's 74 destination/54 source groups. All archived records pass with Complete cleanup.

- The production Docker driver now exposes [guarded creation and trusted-agent startup](guarded-bootstrap.md). It matches the frozen native/provider identity and actual pinned enforcement session, requires the immutable Ethernet floor and rewrites actual quarantine before both create and start. Creation alone leaves the container unstarted. Actual placement admission checks the fixed supervisor, disabled image hooks, capabilities, private namespaces and read-only bundle. Startup returns a cross-checked single dual-stack provider endpoint, not workload Ready. None-network adoption, duplicate start, foreign placement and conflicting endpoint views are refused. Source/DNS/destination binding, live worker orchestration, leases and policy publication remain required.
- Three portable mutation groups use synthetic workload/provider inspections and the existing native identity fixture. The private actual contract persists Starting plus the observed runtime handle before startup; exit 79 stops the producer at that boundary. The network CI now requires full and prepared-exit modes on both actual runc and gVisor, with creation/start counts checked from bounded Docker events and production-worker/native collection. [Workflow validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-guarded-bootstrap-workflow-validation-windows.json) passes actionlint; the composed packet gates are retained and the expanded job permits 40 minutes including its new host build. Successful hosted bootstrap is pending, not inferred from local refusal.
- Final [Windows gates](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-guarded-bootstrap-validation-windows.json) pass strict format/clippy, 175 tests and all binary/example builds. Final [Linux gates](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-guarded-bootstrap-linux-build.json) pass strict checks, 193 tests and both musl executables. The [six-case actual local refusal contract](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-guarded-bootstrap-unavailable-runc-windows-docker.json) independently observes unsupported bridge-family support, refuses an inet-only floor before target runtime creation, publishes no Ready/create success and uses the production worker to collect the owned resources. Docker events confirm zero target runtime creation/start. This is a refusal pass, not successful guarded startup.
- [Four initial Windows stack-overflow attempts](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-guarded-bootstrap-unavailable-nested-probe-failure-windows-docker.json) remain failed with Complete cleanup; separate raw initial, outer-boxing and prepare-boxing snapshots are preserved. Stage evidence reaches connection but not profile completion. Outer boxing alone did not fix the nested driver probe. The private contract now joins a Tokio probe task on the shared driver, completing the real probe without raising stack limits. A first successful task-boundary snapshot is retained alongside final current-source acceptance. The initial full gates passed before this private fix; their production driver source matches the final driver. Historical source differences are recorded separately; final acceptance uses the current-source records.
- The [final 23-case provider contract](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-guarded-bootstrap-provider-runc-windows-docker.json), [seven-case actual expiry-recovery regression](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-guarded-bootstrap-recovery-runc-windows-docker.json) and [21-case API/client regression](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-guarded-bootstrap-api-runc-windows-docker.json) pass with Complete cleanup. The [initial provider attempt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-guarded-bootstrap-provider-initial-runc-windows-docker.json) failed after 19 groups at an unclassified Docker backend error while the owned empty bridge remained observable. Its raw failure/cleanup is preserved. The strict final run with backend diagnostics passes unchanged assertions; no cause or reproduced failure is claimed.
- [Final scoped cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-guarded-bootstrap-cleanup-windows.json) rechecks all 12 installations: 36 inventories, 20 controller IDs, ten bridges and 40 table scopes absent. Task private directories, both disposable image tags and superseded exact owned image identities are collected. [Four exact task-created crash dumps](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-guarded-bootstrap-crashdump-cleanup-windows.json) are also removed only after executable/process/exception/time-window ownership checks; their 7,606,084 bytes, metadata and SHA256 values are recorded. Source, useful caches/tools, raw reports and the current trusted agent remain. NetworkPolicy/SecretInjection stay unadvertised; the full M0-M6 objective remains active.
- Previous recovery commit cdb83b8 passes [portable CI 45603054448](https://github.com/mark0-cn/GoldenHoop/actions/runs/45603054448), [runc/gVisor runtime CI 45603054813](https://github.com/mark0-cn/GoldenHoop/actions/runs/45603054813), [S3 CI 45603054592](https://github.com/mark0-cn/GoldenHoop/actions/runs/45603054592) and [full network CI 45603054507](https://github.com/mark0-cn/GoldenHoop/actions/runs/45603054507). The [17-record network archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-ci-45603054507-archive.json) verifies 142 immutable source files, the new seven-group actual worker recovery, its 23-group provider prerequisite and each runtime's 74 destination/54 source groups. Every raw record passes with Complete cleanup.

- The production [native source-binding path](native-source-binding.md) accepts only provider MAC/IPv4/IPv6 addresses and discovers the sole actual bridge port inside the trusted controller's network namespace. Real sysfs inspection confirms `brif/<port>` points to the interface's `brport`, which has no `ifindex` file. Canonical-link, global interface-index and master checks are repeated before/after the existing source installer. A full owned-rule/native readback returns a typed receipt; failed post-write confirmation fences renewal. The structural observation is read-only and unrelated identifiers are redacted, not source-filter acceptance.
- The Docker driver repeats both provider endpoint views, frozen actual session identity, receipt allocation/address/gateway/revision checks and the controller source digest. Inconsistent/error results after dispatch fence the private channel; EOF is not collection. Duplicate binding refuses before dispatch. The private full bootstrap now binds and independently audits the native source scope while retaining Starting and no user execution/create success. This is a source floor, not a lease or Ready grant. Live worker/DNS/destination/policy/lease integration remains incomplete and NetworkPolicy/SecretInjection unadvertised.
- Two portable mutation groups and three Linux symlink/index/master filesystem models cover wire/native receipt invariants with synthetic inputs. Linux actual-executable tests refuse the new mutation before allocation and in collection-only mode. Final [Windows gates](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-source-binding-validation-windows.json) pass strict format/clippy, 177 tests and all binary/example builds; final [Linux gates](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-source-binding-linux-build.json) pass strict checks, 198 tests and both musl executables. The [23-case provider](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-source-binding-provider-runc-windows-docker.json), [seven-case actual expiry recovery](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-source-binding-recovery-runc-windows-docker.json), [six-case unsupported-kernel refusal](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-source-binding-unavailable-runc-windows-docker.json) and [21-case API/client regression](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-source-binding-api-runc-windows-docker.json) pass with Complete cleanup. Local bridge-family unavailability still prevents positive composed source installation; both actual-runtime gates remain required.
- The [initial Linux build](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-source-binding-initial-linux-build.json) fails at the existing cancellation/expiry file-database fixture's provisioning setup. Its one-second lifetime can expire before the setup dispatch under load. The fixture now provisions using its ordinary lifetime, then explicitly shifts only the synthetic sandbox timestamps before unchanged binding-refusal/history assertions. The targeted case and final complete gates pass. Production deadlines/timeouts are untouched, and real wall-clock expiry remains covered by the actual worker suite. The initial Windows pass is preserved as the earlier fixture snapshot.
- Previous 920ad28 passes [portable CI 45611501593](https://github.com/mark0-cn/GoldenHoop/actions/runs/45611501593), [runc/gVisor API/runtime CI 45611501633](https://github.com/mark0-cn/GoldenHoop/actions/runs/45611501633) and [S3 CI 45611501369](https://github.com/mark0-cn/GoldenHoop/actions/runs/45611501369). Its [network CI 45611501345](https://github.com/mark0-cn/GoldenHoop/actions/runs/45611501345) fails overall: host prerequisites and runc full/prepared-exit pass; runsc completes five startup/NoReady groups and actual native collection, then fails at the late startup-create event assertion. Its prepared-exit is skipped/unverified. The [20-record archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-ci-45611501345-archive.json) verifies 146 immutable source files and all raw bytes, preserving the failed record with Complete cleanup. Both runtimes' existing packet source/destination groups pass; this does not turn the overall failed workflow into acceptance.
- [Exact job diagnostics](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-source-binding-event-capture-diagnostics.json) locate the create-event assertion; original counts were not saved and remain unknown. Historical event eviction during worker probes is an inference supported by Docker's documented 256-event history limit. The contract now saves startup events before worker probes with the same exact creation/start assertions, then records recovery in a later window. [Workflow validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-source-binding-workflow-validation-windows.json) passes actionlint; full source/prepared-exit checks now run before the complete packet regressions to provide earlier integration feedback. New hosted source-binding acceptance remains pending.
- [Final scoped cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-source-binding-cleanup-windows.json) confirms all 12 container/network/volume inventories across four attempts, six exact controller IDs, three bridges and 12 table scopes absent. The structural audit container, private directories, both disposable image tags and superseded task image identities are also checked. Source, evidence, useful caches/tools and the exact current trusted agent remain; unrelated resource identifiers are omitted from the delivered structural/kernel inventory views. Full M0-M6 remains active.


## Protected quarantine DNS and destination composition

- The previous source-only increment 78d1af passed all four hosted workflows. The [21-record network archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-ci-45620851883-archive.json) verifies 149 immutable source files; runc and gVisor each passed full source bootstrap (8 groups), prepared exit before start (7 groups), and all retained packet gates with Complete cleanup. [Workflow summary](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-ci-78d1af-summary.json). The earlier 920ad28 failed record remains preserved.
- The production Rust driver now composes trusted DNS listeners and immutable destination protection after actual source binding. The controller freezes the successful native dispatch and derives DNS lifetime from its original absolute expiry, preserving the 86400-second profile maximum. New private configuration cannot choose a new TTL. The legacy relative fixture path remains separate and cannot issue an original-expiry binding receipt. [Design and current limits](protected-network-binding.md).
- A protected receipt requires live frontend tasks, exact complete quarantine rules, empty live set, actual Ethernet/source/destination floors, native identities, DNS tuples, revision and expiry. The driver repeats both provider views and fresh typed readbacks. Incomplete mutation confirmation or cancellation fences the channel. The private example commits Bound while the sandbox remains Starting; no successful create, user execution or Ready publication follows.
- [Final Windows gates](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-protected-binding-validation-windows.json) pass format, strict Clippy, 182 tests and all binaries/examples. [Final Linux gates](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-protected-binding-linux-build.json) pass strict checks, 203 tests, both musl executables and all three images. Initial Windows/Linux passes are preserved as earlier source snapshots. [Workflow and Python validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-protected-binding-workflow-validation-windows.json) passes.
- The [actual inet readback contract](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-protected-binding-quarantine-readback-windows-docker.json) passes 2 groups on an owned native dual-stack bridge. Its [captured kernel fixture](../crates/egress/tests/fixtures/quarantine-kernel-table.json) underlies 22 rule/identity/lease mutation cases and strict wire authority checks. Two failed formatting assumptions remain recorded with Complete cleanup: JSON timeouts are seconds; meta-iif indices can still render as names with numeric output. Native identity is rechecked around normalization. An [initial fixture build-order failure](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-protected-binding-build-order-diagnostics.json) is documented; subsequent dependency-ordered builds pass.
- Current actual [provider](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-protected-binding-provider-runc-windows-docker.json) 23, [real expiry recovery](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-protected-binding-recovery-runc-windows-docker.json) 7, [unsupported bridge refusal](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-protected-binding-unavailable-runc-windows-docker.json) 6 and [API/client](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-protected-binding-api-runc-windows-docker.json) 21 groups pass with Complete cleanup. The local kernel cannot establish positive bridge/source composition. New full one-hour DNS/destination composition (9 groups) requires separate actual runc and gVisor hosted acceptance; their results are still pending.
- [Final scoped cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-protected-binding-cleanup-windows.json) verifies 24 empty container/network/volume inventories across eight installations, six exact controller IDs, seven bridges and 28 table scopes absent. Private state, disposable images and superseded unreferenced task images are collected; source, evidence, useful caches/tools and the exact current trusted agent remain. Full M0-M6 stays active. Automatic native discovery, exact DNS socket recovery after controller replacement, policy/lease holding and live-worker Ready orchestration remain required; NetworkPolicy and SecretInjection remain unadvertised.


## Exact DNS recovery in a replacement controller

- Initial source/DNS/destination composition at 2706704 passed the complete [network workflow](https://github.com/mark0-cn/GoldenHoop/actions/runs/45629055047). The [22-record archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-ci-45629055047-archive.json) verifies every raw byte and 157 immutable source files: runc and gVisor each pass 9 full-bootstrap and 7 prepared-exit groups, plus all retained packet suites; host quarantine readback also passes. Every record has Complete cleanup. These results establish initial binding, not replacement-controller recovery.
- New private `recover_dns` requires a fresh attached manager, frozen original native lifetime and exact existing source/destination descriptors. It confirms a new complete quarantine revision before rebinding the exact original TCP/UDP tuples, repeats native checks and starts with empty DNS credits and no policy lease. Port collision or uncertain confirmation fences the channel without selecting another port. The Rust driver checks both provider views and fresh receipts; duplicate recovery refuses before mutation. [Recovery design](dns-controller-recovery.md).
- The private allocation example validates recovery input against the existing bound SQLite record and Starting sandbox before a replacement controller may be reserved. The store still requires every earlier epoch positively collected. The dedicated supported-host contract checks settled old-process replacement, changed-port refusal before dispatch, unchanged workload ID/PID/start time, exact socket/floor/expiry preservation, and occupied-port refusal with a complete next-revision deny table. It adds 4 recovery groups to the 9-group full baseline. New 13-group runc/gVisor recovery acceptance is pending.
- [Windows gates](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-dns-recovery-validation-windows.json) pass format, strict Clippy, 184 tests and all binaries/examples. [Linux gates](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-dns-recovery-linux-build.json) pass strict checks, 205 tests, both musl executables and all three images. Portable cases cover original gateway families/canonical scope and rejection of new expiry authority. Actual Linux stdio tests refuse the new operation before attachment and in collection-only mode. [Workflow/Python validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-dns-recovery-workflow-validation-windows.json) passes.
- Current actual [inet readback](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-dns-recovery-quarantine-readback-windows-docker.json) 2, [provider](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-dns-recovery-provider-runc-windows-docker.json) 23, [real expiry recovery](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-dns-recovery-recovery-runc-windows-docker.json) 7, [unsupported bridge refusal](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-dns-recovery-unavailable-runc-windows-docker.json) 6 and [API/SDK/CLI](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-dns-recovery-api-runc-windows-docker.json) 21 groups pass with Complete cleanup. The local Desktop kernel lacks bridge-family filtering; these gates do not establish positive composed DNS recovery or occupied-port behavior.
- [Final scoped cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-dns-recovery-cleanup-windows.json) confirms all 15 container/network/volume inventories across five installations, six exact controller IDs, four bridges and 16 table scopes absent. Private state, disposable images and superseded unreferenced task images are collected. Source, evidence, useful caches/tools and the exact current trusted agent remain. Full M0-M6 remains active. Automatic native discovery, held policy/lease sessions and live worker recovery/Ready orchestration remain required; NetworkPolicy and SecretInjection stay unadvertised.


## Exact changed-binding refusal predicate

- The first replacement run bccd456 failed on both runtimes at the changed-port refusal assertion, before replacement reservation/start. Actual output is Conflict with `allocation contract observation differs`; the test incorrectly expected InvalidRequest. The [11-record failed archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-ci-45634703633-archive.json) verifies 145 immutable source files, 9 passing records and 2 failed recovery records, all with Complete cleanup. Initial full 9/prepared-exit 7 gates passed on both runtimes; later packet gates were skipped. [Exact failed logs](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-dns-recovery-ci-failure-45634703633.json). This is not positive DNS recovery acceptance.
- The predicate now requires the specific Conflict/message and no controller creation intent. It preserves the original metadata and process assertions rather than accepting arbitrary failures. [Replay](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-dns-recovery-refusal-replay-windows.json) applies that same predicate to both actual error frames; [syntax/workflow checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-dns-recovery-refusal-workflow-validation-windows.json) pass. Fresh 13-group replacement/collision gates remain required on both runtimes.
- No Rust source changed. [Source and cleanup verification](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-dns-recovery-refusal-source-validation-cleanup-windows.json) checks the existing Windows 184/Linux 205 strict validation inputs byte-for-byte and freshly confirms all 15 prior installation inventories empty. This correction created no runtime resources or kernel mutations. Native cleanup remains the previously recorded actual observation. Full M0-M6 remains active.


- Previous commit fb5c299 passes all four [CI workflows](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-probe-previous-ci-status.json). Its [24-record network archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-ci-45637718062-archive.json) verifies 160 immutable source files and Complete cleanup in every record. Both runc and gVisor pass full bootstrap (9 groups), prepared exit (7), exact DNS replacement/collision recovery (13) and every retained packet regression. This accepts that previous immutable commit; it does not establish hosted acceptance of the subsequent automatic probes.
- Schema 10 adds typed automatic native probes to the existing durable host-process journal. The [Rust control path](native-probes.md) freezes actual provider identity and original dispatch context, runs a zero-capability UID-1000 discovery process, requires an actual successful exit and matching bounded receipt, positively collects that process, then rechecks the empty provider and gateways before recording the positive native checkpoint. The guarded-bootstrap contract now invokes this path without a manual interface index. Native enforcement plans still require a positive index; historical native payload/event bytes are preserved. A native checkpoint does not grant a policy, lease or Ready state.
- The production worker now handles terminal collection with no native checkpoint. It settles original processes without replaying uncertain creation/start, freezes known provider identity before removal and runs a separately journaled read-only bridge/table absence process with the original expiry and a bounded collection window. A remaining table blocks cleanup; it is not deleted by the read-only probe. The actual final contracts cover [reservation cancellation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-probe-final-reserve-runc-windows-docker.json) (3 groups), [creation acknowledgement loss](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-probe-final-create-loss-runc-windows-docker.json) (4), [start acknowledgement loss](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-probe-final-start-loss-runc-windows-docker.json) (4), and [remaining-table refusal](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-probe-final-table-blocked-runc-windows-docker.json) (4). All pass with Complete cleanup and no workload/native checkpoint publication. The earlier four passing captures remain separately preserved; one supplies the unmodified portable Docker inspection fixture.
- Final [Windows checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-probe-validation-windows.json) pass strict format/clippy, 193 tests and every binary/example build. Final [Linux checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-probe-linux-build.json) pass strict checks, 214 tests and both musl executable builds. Added portable tests refuse probe authority/log/channel mutations and preserve schema-9 enforcement/collection dispatch payloads and history bytes. The [initial test-layout checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-probe-test-layout-initial-validation-windows.json) failed warnings-denied clippy because an inline test module preceded production items; [Linux failed at the same check](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-probe-test-layout-initial-linux-build.json). Moving the tests into their own module resolves the error without suppressing the lint. Earlier 190/211 passing checks predate those portable additions.
- Final actual regressions pass [23 provider groups](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-probe-final-provider-runc-windows-docker.json), [7 real-expiry recovery groups](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-probe-final-recovery-runc-windows-docker.json), [2 quarantine readback groups](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-probe-final-quarantine-readback-windows-docker.json) and [6 unsupported-kernel bootstrap/refusal groups](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-probe-final-unavailable-runc-windows-docker.json), all with Complete cleanup. Local Docker Desktop lacks the bridge nft family; full source/DNS/destination bootstrap remains a mandatory supported-host runc/gVisor gate. The [workflow/syntax check](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-probe-workflow-validation-windows.json) passes actionlint, five Python parses and a pure timeout-fence model. That model is not an injected daemon timeout. The final four probe runs preceded only the addition of auto-native to the harness's existing uncertainty fence; the cleanup/staging proofs reconstruct and identify that exact change separately.
- The [initial API attempt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-probe-api-initial-runc-windows-docker.json) failed after 18 groups at a worker startup timeout. Its cleanup remained Unknown after Docker reported that a container removal was already in progress. [Later scoped recovery](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-probe-api-initial-recovery-cleanup-windows.json) independently collects the remaining exact owned container and agent volume and confirms all three installation inventories empty; it preserves the original failed/Unknown record unchanged. The serial [final API/client retest](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-probe-final-api-runc-windows-docker.json) passes all 21 groups with Complete cleanup using the final binaries and images. This retest does not establish the cause of the earlier startup timeout. Full M0-M6 remains active: held live policy/lease sessions, worker recovery/Ready orchestration, credentials, scoped keys, audit, isolated networking and M4-M6 still require implementation and actual acceptance. NetworkPolicy and SecretInjection remain unadvertised.

- [Final scoped cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-probe-cleanup-windows.json) freshly verifies 54 container/network/volume inventories across all 18 test installations, 31 physical process IDs, 16 bridges and 64 generation-specific table scopes absent. Both disposable image tags and unreferenced verified superseded images are collected; private temporary state is absent. The exact current trusted agent, useful caches/tools, source and raw evidence remain. The previously policy-blocked scratch paths are not retried. The [staging proof](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-probe-staging-proof-windows.json) verifies exact staged bytes, final source snapshots, the bounded timeout-harness change, all 24 immutable prior-CI records/160 sources and the original actual probe capture provenance. Hosted automatic discovery/bootstrap acceptance is pending; full M0-M6 remains active.


- Previous commit 85c595e passes [all four CI workflows](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-policy-readback-previous-ci-status.json). Its [28-record network archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-native-ci-45649509284-archive.json) verifies 169 immutable source files and Complete cleanup in every record. All four pre-native probe/recovery modes pass; both runc and gVisor use automatic discovery for full bootstrap (9), prepared exit (7), exact DNS replacement/collision recovery (13) and all retained packet regressions. This accepts automatic discovery at that immutable previous commit, separately from the new policy worktree.
- The Rust manager now performs [complete effective-policy and finite kernel-lease readback](effective-policy.md). It reconstructs all actual chains, hooks, ordered layered/overlay/port/address rules, DNS redirection and set references from the full configuration, then checks precise native remaining time against monotonic observation bounds and the original lifetime. Policy installation and renewal require this proof; renewal validates the existing live policy before any refresh, so an old revision cannot resurrect an expired kernel lease. Active DNS readback permits only a conservative subset within original source authority; the new-grant handshake still requires every requested positive membership. DNS activation rechecks the full policy and live lease before clearing uncertainty.
- The Docker driver adds protected apply/replace/renew operations and a process-local `VerifiedPolicyLease`. It validates frozen original context, complete fresh receipts and both endpoint observations; its deadline starts before the exchange to subtract communication latency. Duplicate initial activation refuses before mutation; cancellation or unconfirmed mutation fences the session. The private replacement-controller producer now exercises application, renewal, tightening, actual expiry refusal and fresh quarantine, while the database stays Starting and no user execution or Ready is published. The production worker still terminates owned-network journals; worker session ownership, renewal scheduling and Ready/recovery integration remain required.
- The [final seven-group actual contract](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-policy-readback-core-final-runc-windows-docker.json) passes with Complete cleanup using the final pinned fixture. It verifies real static, layered, DNS and staged-set rules, refuses a real unconditional-accept mutation despite unchanged owner/revision/live element, and runs the production Rust executable through apply/renew/tamper/expiry/original-lifetime clipping. The partial floor setup correctly refuses a full protected receipt. Its namespace has no host network access or mounts. Four unmodified actual captures supply portable shape, authority and duration tests; model mutations are not packet-delivery or full-host acceptance. Earlier [five-group capture](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-policy-readback-structure-v3-runc-windows-docker.json) and [initial seven-group producer](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-policy-readback-manager-initial-runc-windows-docker.json) remain preserved as earlier source snapshots.
- Final [Windows checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-policy-readback-validation-windows.json) pass strict format/clippy, 200 tests and every binary/example build. Final [Linux checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-policy-readback-linux-build.json) pass strict checks, 221 tests and both musl builds. New tests cover complete actual captures, altered policy/authority, finite expiry and sample latency, periodic observation versus new-grant authority, receipt/context/configuration mutations and refusal to supply extra inspection authority. Actual Linux stdio tests also reject the new operation before allocation and in collection mode.
- Current actual regressions pass [23 provider groups](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-policy-readback-provider-runc-windows-docker.json), [7 real-expiry recovery groups](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-policy-readback-recovery-runc-windows-docker.json), [2 quarantine readback groups](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-policy-readback-quarantine-readback-windows-docker.json), [6 unsupported-kernel refusal groups](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-policy-readback-unavailable-runc-windows-docker.json) and [21 API/client groups](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-policy-readback-api-runc-windows-docker.json), all with Complete cleanup. [Workflow validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-policy-readback-workflow-validation-windows.json) passes syntax/actionlint. Host CI adds the seven-group actual component gate; both routed runtimes add a mandatory 13-group fully protected policy/renewal/tightening/expiry gate after DNS recovery and before retained packet regressions. Local Docker Desktop lacks the bridge nft family, so successful full protected-driver acceptance remains pending on supported CI hosts.
- Initial private-namespace attempts remain Failed with Complete cleanup: CLI capability spelling admission, Windows text-mode CRLF input, a mutable JSON-index panic, omitted redundant TCP dependencies in actual nft output, and an invalid zero-level policy fixture were corrected without weakening rule/authority comparison. [Initial Linux validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-policy-readback-initial-linux-build.json) passed 218 tests in its first image stage, then failed formatting in the next stage because sources changed between snapshots; it is not final acceptance. A [single subsequent host build](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-policy-readback-host-v2-linux-build.json) passed 219 tests before later additions. Final sources were frozen for the successful 200/221 checks. The first final component record passed seven groups but used absolute source keys; its [separate corrected run](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-policy-readback-core-final-runc-windows-docker.json) records repository-relative hashes and leaves the old bytes unchanged. The isolated check/echo experiment supplies no policy acceptance claim.
- [Final scoped cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-policy-readback-cleanup-windows.json) confirms 48 installation/attempt inventories empty, 16 recorded physical IDs absent, ten private namespace attempts collected, and four actual host bridges plus 16 generation-specific host table scopes absent. Initial missing physical captures are inventory checks, not invented ID observations. Disposable tags and verified unreferenced superseded images are collected; the exact current trusted agent, useful caches/tools, source and raw evidence remain. Previously policy-blocked scratch paths are not retried. The [staging proof](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-policy-readback-staging-proof-windows.json) checks exact staged bytes, final source hashes, actual fixture provenance and all 28 prior-CI records/169 immutable sources. Full M0-M6 remains active, including live worker orchestration, credentials, scoped keys, audit, isolated networking and M4-M6. NetworkPolicy and SecretInjection remain unadvertised.


## Worker-held protected policy sessions and durable desired state

- The complete [network workflow at 9e868dd](https://github.com/mark0-cn/GoldenHoop/actions/runs/45660469608) passes all 31 actual records with Complete cleanup. The [immutable archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-policy-readback-ci-45660469608-archive.json) verifies 181 source files, including both 13-group full protected-policy gates, the host 7-group finite-lease/readback contract and every retained native, DNS and packet regression. [All four workflows](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-worker-policy-previous-ci-status.json) pass at that exact commit. These results accept the earlier driver/manager components, not the subsequent live-worker changes below.
- Schema 11 now stores complete desired configuration/version, original protected recovery context, approved upstream, worker/controller ownership and fenced policy attempts with append-only transition history. Desired updates invalidate old acknowledgements and Running observations before I/O; in-flight old acknowledgements and old owners refuse. Real file-backed tests cover update races, restart, historical acknowledgements, physical-ID reuse and mandatory previous-epoch collection. Existing migration fixtures now model their true older schemas and preserve original history bytes.
- The production [worker-held session path](worker-network-policy.md) adopts only explicitly staged complete Bound allocations. Its dedicated task settles the producer, creates a fresh journaled epoch, restores exact DNS under quarantine, applies and reads back the complete policy and holds the nonserializable monotonic lease. Renewal runs independently of ordinary reconciliation slots. Ready and every agent/file/artifact/diagnostic dispatch require a current local lease, matching desired version/owner, Bound allocation, Running controller journal, exact physical controller ID and current worker registration. Pause fences and collects the actor; resume requires fresh quarantine/DNS/policy before commands. Runtime identity is preserved. Legacy and partial journals retain terminal collection.
- Final [Windows checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-worker-policy-final-validation-windows.json) pass fmt, strict workspace Clippy, 202 tests and all binaries/examples. Final [Linux checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-worker-policy-final-linux-build.json) pass strict checks, 223 tests, both musl executables and all three images. Actual [quarantine readback](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-worker-policy-final-quarantine-readback-windows-docker.json) 2, [controller/provider](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-worker-policy-final-provider-runc-windows-docker.json) 23, [expiry recovery](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-worker-policy-final-recovery-runc-windows-docker.json) 7, [unsupported-kernel refusal](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-worker-policy-final-unavailable-runc-windows-docker.json) 6 and [API/SDK/CLI](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-worker-policy-final-api-runc-windows-docker.json) 21 groups pass with Complete cleanup. An initial complete 59-group run before the additional collection-state dispatch checks remains preserved separately. The final source snapshot was frozen for the repeated checks. [Python/workflow validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-worker-policy-workflow-validation-windows.json) passes.
- The new mandatory hosted worker contract adds six groups to the unchanged nine-group protected-bootstrap baseline on each runtime: trusted staging without Ready, actual activation/command stdout and explicit exit, held renewal beyond ten seconds, dynamic tightening with desired-version CAS, pause/resume and actual worker kill/kernel expiry/new-epoch recovery. It checks unchanged runtime ID/PID/start time and final native collection. These new 15-group runc/gVisor gates are pending; the local Desktop kernel lacks bridge-family nft support and cannot establish this positive composition. Initial public provisioning, public policy operations, hierarchy network composition and capability probes still remain required. NetworkPolicy and SecretInjection remain unadvertised.
- [Initial failures](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-worker-policy-initial-failures-windows.json) record the synthetic duplicate physical ID, private CLI enum parsing and artificial old-schema fixture corrections. [Final scoped cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-worker-policy-final-cleanup-windows.json) confirms all 30 installation-scoped container/network/volume inventories empty, 14 recorded physical IDs absent, eight actual host bridges and 32 generation-specific table scopes absent. Contract private state, disposable image tags and verified unreferenced superseded task images are collected; source, evidence, useful caches and the exact current trusted agent remain. Cleanup is explicitly Partial because automatic approval rejected removal of this test-created temporary directory: `C:/Users/75741/AppData/Local/Temp/.tmpKSb2iK`. It still exists and was not retried through another tool. Previously blocked scratch paths also remain unretried. Full M0-M6 remains active, including public network orchestration, credentials, scoped keys, audit, isolated networking and M4-M6.


## Replacement-worker registration and verified restart observation

- The [first worker workflow](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-worker-ci-45670005208-archive.json) at 064d98d is Failed: all 20 raw records have Complete cleanup and 172 immutable source files are verified. Eighteen records pass; both worker tests fail after twelve groups at the same final new-owner assertion. Actual initial activation/command stdout and exit, held renewal beyond ten seconds, tightening and pause/resume pass. The restart poll accepted old Running/Active metadata before new ownership; actual final worker recovery and the later skipped packet gates are not accepted. [Exact failure context](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-worker-policy-ci-failure-45670005208.json) and both raw captures are preserved.
- `register_worker` now uses one immediate SQLite transaction to fence older workers' policy acknowledgements and Running observations before publishing a replacement registration. Desired policy, physical runtime identity, ever-running evidence and historical events remain. Heartbeats with the same process identity preserve the current acknowledgement. The file-backed restart test now checks this boundary as well as old-process collection and old-owner refusal. No persisted observation becomes a monotonic lease.
- The hosted observation helper now checks current registration identity/heartbeat, desired version, controller epoch and physical ID, then requires an actual authenticated loopback diagnostics response through the private process-local lease gate with a running, unpaused matching runtime. It retains the original new-worker/new-epoch assertions and additionally requires the healthy tightening path to retain its owner. Proxying and redirects are disabled and registration tokens are not recorded. [Both captured stale observations and sixteen filter mutations](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-worker-registration-final-observation-replay-windows.json) refuse; that read-only replay and AST/actionlint checks do not claim native lease acceptance.
- Current [Windows validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-worker-registration-validation-windows.json) passes fmt, strict workspace Clippy, 202 tests and all binaries/examples. [Linux validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-worker-registration-linux-build.json) passes strict checks, 223 tests, both musl executables and all three images. Actual [quarantine](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-worker-registration-quarantine-readback-windows-docker.json) 2, [provider](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-worker-registration-provider-runc-windows-docker.json) 23, [expiry](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-worker-registration-recovery-runc-windows-docker.json) 7, [kernel refusal](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-worker-registration-unavailable-runc-windows-docker.json) 6 and [API/SDK/CLI](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-worker-registration-api-runc-windows-docker.json) 21 groups pass with Complete cleanup. The corrected complete 15-group worker gates remain required on both supported CI runtimes; the local kernel still lacks bridge-family nft support.
- [Scoped cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-worker-registration-cleanup-windows.json) confirms 15 installation inventories empty, seven physical IDs absent, four actual host bridges and sixteen generation-specific table scopes absent. Contract private state, disposable images and verified unreferenced superseded images are collected; source, useful caches, definitive evidence and the current trusted agent remain. The obsolete intermediate replay is superseded by the definitive current-source replay. Cleanup remains Partial solely because the previously policy-blocked `.tmpKSb2iK` directory still exists; neither it nor earlier blocked scratch paths were retried. Full M0-M6 remains active, including public network provisioning/updates, hierarchy networking, credentials, scoped keys, audit and M4-M6. NetworkPolicy and SecretInjection remain unadvertised.

## Versioned public policy intent and protected acknowledgement

- Previous registration-fencing commit 2227e69 passes [all four workflows](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-public-policy-previous-ci-status.json). Its [network archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-worker-ci-45674947265-archive.json) retains all 33 Passed/Complete raw records and verifies 187 source files against immutable 2227e69. Both complete 15-group worker gates and every retained native, policy, DNS and packet gate pass. This accepts the private staged worker path, independently of the new public-source implementation.
- Schema 12 separates per-node own-policy versions, change targets and historical source acknowledgements. Effective configurations derive transactionally from root-to-node user intent plus an immutable administrator binding. Public requests cannot inject a compiled configuration, administrator exceptions or controller/lease identities. Legacy private rows omit the optional public-source field; the explicit 11-to-12 migration test preserves exact policy, controller, sandbox, operation and history payload bytes without promoting old rows.
- A compare-and-set update atomically compiles and fences affected live descendants. Pending children stage the latest lineage; incompatible legacy running descendants refuse and roll back the entire intent/idempotency reservation. Each operation tracks source versions rather than an obsolete whole child configuration, waits for native confirmation on every target, and can use positively collected descendant absence. An unapplied changed node cannot succeed solely because it disappeared. Supersession cancels unconfirmed changes. SQLite intent and historical acknowledgements never become live monotonic authority.
- Authenticated desired-only GET and bounded/idempotent PUT routes, Rust SDK/CLI, synchronous/asynchronous Python SDK and exported DTO schemas are implemented. [Contract documentation](network-policy.md) explains current binding prerequisites, replay, operation completion and finite revocation limits. Current normal public creation remains none-network. Layered child admission/allocation requires a trusted public protected parent and an enforcing profile; legacy/private parent refusal remains covered. Inherited termination is persisted before the owned-network reconciliation branch collects a child.
- Eight file-backed domain groups cover compiler floors, ancestor races, concurrent child intent, pending staging, supersession/replay/reopen, whole-transaction rollback, feature ceilings and migration. Controller/native receipts in those tests are explicitly synthetic. The in-process HTTP test covers authentication, worker-independent desired reads, unknown fields, missing idempotency, 64 KiB limits and unsupported mutation. [Windows validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-public-policy-validation-windows.json) passes formatting, strict workspace Clippy, all 211 Rust tests and binaries/examples. [Linux validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-public-policy-linux-build.json) passes strict checks, all 232 tests, both musl binaries and three images. [Protocol validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-public-policy-contract-validation-windows.json) passes all 26 Python SDK tests, actionlint, in-memory syntax checks and the three new exported schemas.
- Exact-current-source actual local regressions pass [quarantine readback](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-public-policy-quarantine-readback-windows-docker.json) 2, [controller/provider](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-public-policy-provider-runc-windows-docker.json) 23, [expired recovery](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-public-policy-recovery-runc-windows-docker.json) 7, [unsupported bridge kernel](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-public-policy-unavailable-runc-windows-docker.json) 6 and [API/SDK/CLI](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-public-policy-api-runc-windows-docker.json) 21 groups, all with Complete cleanup. This local kernel still cannot run positive bridge-family protected composition. A new supported-host gate on each of runc/gVisor exercises the real API, CLI/Rust SDK, public-source native acknowledgement, same-session tightening, paused intent, API restart/replay and fresh resume epoch. Those new results are pending; public initial provisioning and actual hierarchy networking remain unverified.
- [Final scoped cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-public-policy-cleanup-windows.json) freshly confirms all 15 installation inventories empty, seven physical IDs absent, four actual host bridges and sixteen generation-specific table scopes absent. Test-private directories, disposable image tags and verified unreferenced superseded images are collected; the current trusted agent, useful caches, source and evidence remain. Cleanup is Partial because the three already policy-blocked historical temporary directories still exist; none was retried through another tool. Full M0-M6 remains active, including public provisioning/capability probes, hierarchy networking, credentials, scoped keys, audit and M4-M6. NetworkPolicy and SecretInjection remain unadvertised.

## Public protected creation and settled dispatch

- The worker now owns initial protected creation: durable allocation intent, actual bridge creation/discovery, journaled controller creation, inet/Ethernet denial, fixed-supervisor preparation, physical identity persistence before start, actual source/DNS/destination binding, and fresh public-source staging. The held policy actor still grants execution only after actual native confirmation. A partial dispatched allocation is collected; an uncertain never-running node without an allocation cannot fall through to none-network creation. Workload preparation failure must confirm native collection before cleanup can complete.
- Optional [administrator network configuration](network-policy.md) keeps profiles publicly Unavailable while a private root/child deployment probe runs real commands and policy changes, then confirms cascade collection. Only that actual successful probe publishes NetworkPolicy; failed primitives leave the profile Unavailable and unknown cleanup prevents startup. Interrupted internal probe roots have an atomic durable marker, are collected on replacement startup and stay absent from public sandbox listings. Configurations without this option retain their previous none-network behavior and do not advertise NetworkPolicy. The CLI adds bounded `--network-policy FILE` to root and isolated creation and requires that capability even for explicit default-deny input.
- Schema 13 records the only bridge and workload create dispatches immediately before actual daemon writes. A correlated daemon response or a freshly validated matching owned physical ID can settle them. EOF, client transport failure, timeout and empty inventory cannot. Unsettled writes block both physical/native collection and durable absence confirmation. Physical workload identity commits before supervisor start. No creation dispatch is replayed, and schema migration invents no settled dispatch or lease. New 12-to-13 and retained 11-to-current migration tests preserve exact public/private intent, acknowledgement and history payload bytes.
- At fc5f2b1, [portable, runtime and storage workflows pass](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-public-bootstrap-previous-ci-status.json), but the [22-record network archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-public-policy-ci-45685023701-archive.json) has 20 Passed and two Failed public-policy records, all with Complete cleanup and 196 immutable source files verified. Both public gates reach thirteen groups, including actual initial native policy, commands, API/SDK, tightening and paused API restart/replay, then fail because resume cancels independent pending policy intent. Desired-state supersession now targets lifecycle operation kinds only. A new file-backed regression preserves pending policy identity across pause/resume until explicit acknowledgement. Final actual public resume and the skipped packet gates from fc5f2b1 are not accepted.
- The [actual Windows initialization failure](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-public-bootstrap-initial-stack-overflow-windows.json) exposes a large nested async state overflowing the main stack. Owned probe tasks and heap-pinned composition boundaries correct this; the subsequent actual refusal/cleanup path passes. Original input bytes are preserved for the stack failure, the earlier premature image-dependency attempt, the unavailable-profile 503 expectation correction and a successful pre-comment refusal capture. Their provenance is separate from current acceptance and from immutable fc5f2b1 evidence.
- Current [Windows validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-public-bootstrap-validation-windows.json) passes formatting, strict workspace Clippy, all 216 Rust tests and all binaries/examples. [Linux validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-public-bootstrap-linux-build.json) passes strict checks, all 237 tests, both musl executables and three images. Twelve file-backed policy groups include source/ancestor races, lifecycle independence, private probe markers, dispatch CAS/replay/unknown-settlement refusal and byte-preserving migrations; their native/controller receipts are explicitly synthetic. [Workflow validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-public-bootstrap-workflow-validation-windows.json) passes current Python AST/actionlint and verifies the exact thirteen unchanged SDK inputs from the prior 26-test acceptance.
- Actual local checks pass [public creation refusal](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-public-bootstrap-create-unavailable-windows-docker.json) 1, [quarantine readback](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-public-bootstrap-quarantine-readback-windows-docker.json) 2, [controller/provider](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-public-bootstrap-provider-runc-windows-docker.json) 23, [expired recovery](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-public-bootstrap-recovery-runc-windows-docker.json) 7, [unsupported bridge kernel](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-public-bootstrap-unavailable-runc-windows-docker.json) 6 and [API/SDK/CLI](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-public-bootstrap-api-runc-windows-docker.json) 21 groups, all with Complete cleanup. The new supported-host gate adds real public root/CLI/child creation through all five lineage levels, ancestor updates, paused replay/resume, replacement-worker recovery without recreation, unallocated uncertainty, failed workload collection and independent native absence. Those positive results, the corrected public sixteen-group gates and the subsequent complete packet matrix remain required on both runc and gVisor.
- [Final resource cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-public-bootstrap-cleanup-windows.json) rechecks all 27 installation-scoped inventories empty, twenty recorded physical container IDs absent, seven actual host bridges and twenty-eight generation table scopes absent. All task-private attempt directories, disposable controller/fixture tags and verified superseded agent images are absent; the current trusted agent remains. The [artifact inventory](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-public-bootstrap-obsolete-artifact-inventory-windows.json) derives current Cargo executables and verifies old test-output ownership through dependency files and package fingerprints. [Native PowerShell cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-public-bootstrap-obsolete-artifact-cleanup-windows.json) removes 534 stale EXE/PDB files, 17,656,114,688 bytes, while retaining all 87 current executables, libraries and useful caches. Fourteen outputs whose ownership was not proven remain untouched. Overall cleanup remains Partial solely because the three historical policy-blocked temporary directories still exist; none was retried through another tool. Full M0-M6 remains active, including supported-host public network acceptance, credentials, scoped keys, audit and M4-M6. SecretInjection remains unadvertised.

## Cancellation during collection and observable deployment probes

- The [immutable 41ab2d0 network archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-public-bootstrap-ci-45699039165-archive.json) retains twenty-two actual records, verifies 224 source files and records three failures with Complete cleanup throughout. Both sixteen-group public policy API/SDK/paused-resume gates pass. The occupied-table pre-native gate correctly refuses cleanup while a table remains and later confirms native absence, but fails its final-state assertion because cancellation became Failed. Both new public creation gates observe an Unavailable deployment probe before any public creation group passes. Skipped subsequent packet gates are unverified at 41ab2d0. [Separate workflow observations](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-public-recovery-previous-ci-status.json) retain exact handles and do not promote unfinished jobs.
- For never-running owned allocations, an error during effective termination now continues cancellation. A previously Failed observation remains Failed; a preparation error while Running is still failed creation. Actual physical/native collection and unsettled-create gates are unchanged. The original four reserve/create-loss/start-loss/table-blocked runtime contracts and their Terminated/absence assertions are retained without relaxing them.
- The original public creation failure preserves only a generic probe error, so it does not establish a cause. The worker now adds stage context and failure observations limited to control identities, state, source revisions and pending execution results. It omits the worker bearer, agent handles, command input/output and controller ownership tokens. The controlled public creation harness saves separate read-only probe journal/history snapshots before collecting its test database. Diagnostics are neither an atomic applied-state snapshot nor a live lease or native cleanup receipt. The positive supported-host probe remains unresolved and unaccepted.
- Exact final [Windows checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-public-recovery-final-validation-windows.json) pass formatting, strict workspace Clippy, 216 Rust tests and all binaries/examples. [Linux checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-public-recovery-final-linux-build.json) pass strict validation, 237 Rust tests, both musl executables and three images. [Protocol/workflow validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-public-recovery-workflow-validation-windows.json) passes both Python AST checks and actionlint and verifies thirteen unchanged SDK files against their prior 26-test record.
- All ten [final actual local contracts](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-public-recovery-final-backend-regressions-windows.json), 75 groups, pass with Complete cleanup: reserve 3, create-loss 4, start-loss 4, table-blocked 4, configured-kernel refusal 1, quarantine readback 2, controller/provider 23, expired recovery 7, guarded-kernel refusal 6 and API/Rust/Python/CLI 21. The first fix-only batch is retained separately; the [source and cleanup audit](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-public-recovery-cleanup-windows.json) distinguishes its exact inputs from the later diagnostic additions rather than treating it as final-source acceptance. Local bridge-family support remains unavailable, so these results do not establish successful automatic public creation or hierarchy.
- The same audit checks 4,436 recorded source inputs, sixty installation-scoped inventories empty, thirty-seven recorded container IDs absent and independent actual absence of eighteen bridge scopes and seventy-two generation table scopes. Test-private directories, disposable image tags and verified unreferenced superseded images are collected. The exact current trusted agent, current executables, useful caches, source and evidence remain. Cleanup is Partial solely because the three historical temporary paths whose deletion was automatically rejected as blocked by policy still exist; none was retried through another tool. Full M0-M6 remains active, including public network creation/hierarchy, credentials, scoped keys, audit and all M4-M6 runtime/release gates. SecretInjection stays unadvertised.

## Renewal headroom and inherited readiness

- The [immutable ae75dbc network archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-public-recovery-ci-45704303834-archive.json) verifies 226 source files and retains twenty-four raw records, all with Complete cleanup. All ten host records now pass, including the unchanged four-group occupied-table cancellation assertion; both complete sixteen-group public policy gates also pass. Both public creation probes still fail child readiness before accepting any private command or public creation group. Their journals show repeated child Active/Fenced epochs and Paused observations with desired Running. The gVisor root is observed Unknown while its policy remains Active and it waits for a fresh protected lease. Metadata application is not execution readiness. [Workflow status](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-lease-headroom-previous-ci-status.json) records exact parent handles; unfinished jobs are not promoted.
- [Diagnosis](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-lease-headroom-diagnosis.json) separates these observations from an inferred cause. A verified lease deducts complete exchange latency, and the holder previously waited two seconds after an exchange regardless of its actual remaining budget. That delay can outlast its published readiness window. The holder now renews when the remaining verified duration is at most half the existing ten-second maximum, or the existing two-second interval elapses. Native lifetime, one-second publication margin, current owner/source verification, deadlines, resource limits and fail-closed behavior are unchanged. Supported-host retesting must establish whether this removes the archived inherited-pause oscillation; it is not yet a confirmed fix for public creation.
- The controlled creation harness now samples a single read-only joined metadata query during worker startup and retains at most 256 changes per launch with an explicit dropped-sample count. It records no command input, worker bearer or ownership token, performs no write or acknowledgement, and leaves the startup deadline unchanged. Polling can miss shorter transitions and proves no native authority or absence. Existing nine-table failure snapshots remain available independently.
- Current [Windows validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-lease-headroom-validation-windows.json) passes formatting, strict workspace Clippy, 216 Rust tests and all binaries/examples. [Linux validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-lease-headroom-linux-build.json) passes strict checks, 237 Rust tests, both musl executables and all three images. [Protocol/workflow validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-lease-headroom-workflow-validation-windows.json) passes both Python AST checks and actionlint and verifies thirteen unchanged SDK inputs against their prior 26-test acceptance.
- All ten [actual local contracts](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-lease-headroom-backend-regressions-windows.json), 75 groups, pass with Complete cleanup: four producer-loss/occupied-table modes, configured-kernel refusal, quarantine readback, controller/provider, expired recovery, guarded refusal and full API/Rust/Python/CLI. The Desktop kernel still lacks bridge-family support, so these results do not exercise successful protected parent/child renewal or accept the new public path.
- [Scoped cleanup and source verification](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-lease-headroom-cleanup-windows.json) checks 2,218 recorded inputs, thirty empty installation inventories, twenty recorded container IDs absent, nine bridge scopes absent and thirty-six generation table scopes absent. Test-private directories, disposable tags and verified unreferenced superseded images are collected. The exact current trusted agent, useful caches, current executables, source and raw evidence remain. Overall cleanup remains Partial solely because the three previously policy-blocked temporary paths still exist; no retry or alternate deletion tool was used. Full M0-M6 remains active, including public creation/hierarchy, credentials, scoped keys, redacted audit and all M4-M6 runtime and release gates. SecretInjection remains unadvertised.

## Private probe completion and precise readiness observations

- The [immutable 70a2ad2 network archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-probe-completion-ci-45709448654-archive.json) verifies 226 source files and preserves twenty-three raw records, all with Complete cleanup. Both sixteen-group public policy gates pass. Both automatic creation probes still fail child readiness before any private command or public creation group is accepted. Their 66/70 sampled startup observations show root Running/Unknown changes with Active policy and inherited child pauses. Earlier renewal did not remove this failure; the exact readiness refusal remains unestablished. The independent host readback gate also fails at owned TCP DNS-listener binding after five groups; its original errno/address was not captured. [Diagnosis and sampled transitions](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-probe-completion-diagnosis.json) preserve these limits.
- A separate source audit finds that `finish_operations` always refused success for the known private `network_profile_probe` kind. The new file-backed three-scenario regression [fails before the fix](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-probe-completion-initial-domain-regression.json) with exit 101 and the expected observation refusal, then passes with the explicit historical-Running/normal-Terminated/Complete-cleanup guard. Never-running, failed and incompletely collected probes still reject success; unknown operation kinds still reject. Reopened state retains the successful private result and completed probes remain hidden from public listings. These synthetic observations test the durable contract only. This bug was not reached in the archived child-readiness failures; actual commands, policy observations and confirmed collection remain necessary before capability publication.
- Dispatch checks now retain distinct static reasons for missing/expired private readiness, ended controller tasks, inactive allocation/policy, owner/revision/registration changes and non-running lifecycle. Existing predicate order, native ten-second lifetime, one-second publication margin, owner/source verification, resource limits, deadlines and actual execution assertions remain unchanged. No readiness failure is converted to success. The independent fixture gives its unique no-peer private IPv6 address explicit `nodad` and requires actual TCP/UDP binds before exercising the production manager. Its [seven native readback groups](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-probe-completion-final-policy-readback-windows-docker.json) pass locally. This is a fixture precondition, not evidence of the original hosted failure's cause or public protected readiness; production DAD is unchanged.
- [Final Windows validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-probe-completion-final-validation-windows.json) passes formatting, strict workspace Clippy, 217 Rust tests and all binaries/examples. [Final Linux validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-probe-completion-final-linux-build.json) passes strict checks, 238 Rust tests, both musl executables and all three images. Earlier successful builds are retained separately with their pre-diagnostic source provenance. [Protocol/workflow validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-probe-completion-workflow-validation-windows.json) passes four Python AST checks and actionlint and verifies thirteen unchanged SDK inputs against their prior 26-test result. All eleven [actual local contracts](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-probe-completion-final-backend-regressions-windows.json), 82 groups, pass with Complete cleanup. The Desktop kernel cannot exercise successful protected creation; its refusal and collection remain separate from supported-host acceptance.
- [Exact prior workflow statuses](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-probe-completion-previous-ci-status.json) record successful 70a2ad2 portable/S3 workflows and successful ae75dbc runtime/S3 workflows. The separate [70a2ad2 runtime archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-probe-completion-ci-45709448657-archive.json) verifies 239 source files and preserves twenty raw records with Complete cleanup. gVisor passes; runc's public API suite fails after 26 accepted groups because a paused deadline tree reports Terminated/Complete with desired Paused. The failed suite remains failed. This lifecycle state-consistency regression requires its own diagnosis and fix; the local 21-group API pass does not erase it.
- [Independent scoped cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-network-probe-completion-cleanup-windows.json) checks 2,705 recorded source inputs, thirty installation inventories empty, twenty-one physical container IDs absent, nine host bridge scopes absent and thirty-six generation table scopes absent. The standalone readback attempt's label inventory is empty and its private namespace is collected with its container. Test-private directories, disposable controller/fixture tags and verified unreferenced superseded images are collected. The exact current trusted agent, current executables, useful caches, source and raw evidence remain. Overall cleanup is Partial solely because the three historical temporary paths whose deletion was automatically rejected as `blocked by policy` still exist; none was retried through another tool. Full M0-M6 remains active, including public creation/hierarchy, the observed runc lifecycle regression, credentials, scoped keys, redacted audit and all M4-M6 runtime/release gates. SecretInjection remains unadvertised.

## Durable effective termination before collection

- The [diagnosis](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-lifecycle-termination-intent-diagnosis.json) checks the immutable 70a2ad2 runc API failure against its recorded source: after 26 accepted groups, a 15-second paused tree reports Terminated/Complete with desired Paused. The first effective-termination check persists intent, while the later check after asynchronous runtime observation can enter collection without that write. Its unique reason matches the failed record. Store observations deliberately preserve durable desired state, and a fully collected node can leave the work scan. The exact observation latency was not measured; the missing intent path is confirmed independently of that timing explanation.
- The worker collection entry now rechecks effective termination and commits the existing idempotent tree-close intent before controller/runtime removal. It reloads the stored sandbox and preserves all actual absence requirements. This also covers effective ancestor closure that arrives after the earlier check. No expiry time, resource limit, runtime profile, test assertion or network readiness condition changes.
- [Windows validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-lifecycle-termination-intent-validation-windows.json) passes formatting, strict workspace Clippy, 217 Rust tests and all binaries/examples. [Linux validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-lifecycle-termination-intent-linux-build.json) passes strict checks, 238 Rust tests, both musl executables and all three images. All eleven [actual local contracts](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-lifecycle-termination-intent-backend-regressions-windows.json), 82 groups, pass with Complete cleanup. The unchanged API contract retains its 15-second paused-tree deadline, desired-Terminated assertion, API-down collection, native absence and Rust/Python/CLI checks. The original failed hosted comparison remains failed; current-source hosted acceptance is still required.
- The [immutable f79409c network archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-lifecycle-termination-intent-ci-45714471223-archive.json) verifies 226 source files and preserves twenty-four records, all with Complete cleanup. All ten host records pass, including seven native policy readback groups; both sixteen-group public policy gates also pass. Both automatic creation probes still fail child readiness before any private command or public creation group. Their 79/75 startup samples contain 32/30 root observations with the precise published-private-readiness-expired refusal. Exchange duration remains unmeasured. The collection-intent fix does not change that renewal path or establish public creation/hierarchy support. [Prior workflow statuses](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-lifecycle-termination-intent-previous-ci-status.json) record successful portable CI and still-running runtime/S3 workflows without promoting unfinished gates.
- [Independent cleanup and source verification](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-lifecycle-termination-intent-cleanup-windows.json) confirms 2,277 current source inputs, thirty empty installation inventories, twenty recorded physical container IDs absent, nine host bridges absent and thirty-six generation table scopes absent. The standalone private readback namespace is collected and its attempt inventory is empty. Test-private directories, disposable tags and verified unreferenced superseded images are collected; the exact current trusted agent, current executables, useful caches, source and evidence remain. Cleanup is Partial solely because the three historical temporary paths whose deletion was automatically rejected as `blocked by policy` still exist; none was retried through another tool. Full M0-M6 remains active, including exact-source lifecycle retesting, public protected creation/hierarchy, credentials, scoped keys, redacted audit and all M4-M6 runtime/release gates. SecretInjection remains unadvertised.

## Lease budgets at sampling start

- [Source diagnosis and temporal model](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-policy-sampling-budget-diagnosis.json) identify a conservative accounting mismatch: the manager previously measured remaining lease time after full sampling, while the private client anchored that duration at request start. Two [clock regressions fail against the extracted original calculation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-policy-sampling-budget-initial-domain-regression.json), then pass unchanged with sampling-start accounting. The red artifact retains exact source snapshots. The model proves the duration transfer without assuming matching monotonic epochs; its example is not a measured CI trace.
- Effective receipts now pair their wall timestamp with the monotonic sampling start and return a rounded-down budget against the same minimum of verified native and legitimately issued cached deadlines. Sampling must still finish before that same lease expires. Reversed, expired, zero and over-maximum budgets reject. Full native/source/destination/context checks, original absolute expiry, ten-second maximum, client request-start anchoring, intersected private deadlines and the one-second publication margin remain. Five critical boundary source files are byte-identical to 8353aed. Serialized receipts still cannot reconstruct dispatch authority. Current-source supported-host liveness remains to be established.
- [Windows validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-policy-sampling-budget-validation-windows.json) passes formatting, strict workspace Clippy, 219 Rust tests and all binaries/examples. [Linux validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-policy-sampling-budget-linux-build.json) passes strict checks, 240 Rust tests, both musl executables and all three images. Both new clock tests pass on each platform. All eleven [actual local contracts](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-policy-sampling-budget-backend-regressions-windows.json), 82 groups, pass with Complete cleanup, including the seven real manager readback/tamper/original-lifetime groups. The Desktop kernel's missing bridge-family support still limits public protected creation to its actual refusal/collection gate.
- The [immutable 8353aed network archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-policy-sampling-budget-ci-45717051531-archive.json) verifies 226 source files and preserves twenty-four records with Complete cleanup. All ten host records and both sixteen-group public policy gates pass. Runc completes its environment-probe group with six actual successful root/child commands and collection. The subsequent public root and child creation operations succeed, while the third remains Running with the root Unknown due to published private readiness expiry and descendants Paused. The full five-level case remains failed. GVisor fails private child readiness before commands. This partial progress does not reduce the required hierarchy or establish acceptance for the current budget change.
- The separate [f79409c runtime archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-policy-sampling-budget-ci-45714471330-archive.json) verifies 239 source files and twenty records, all passed with Complete cleanup. Both actual runc/gVisor API suites complete 28 groups, including Rust, Python sync/async and CLI loops over all six languages. The [f79409c S3 archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-policy-sampling-budget-ci-45714471421-archive.json) instead records failure after 27 API groups during Rust SDK TSLab startup, with ZeroMQ EBUSY and Complete cleanup. The [later 8353aed S3 archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-policy-sampling-budget-ci-45717051465-archive.json) records a separate successful suite. The earlier startup failure remains under investigation; this increment changes no kernel adapter or language dependency. [Workflow observations](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-policy-sampling-budget-previous-ci-status.json) retain exact handles and do not promote still-running jobs.
- [Independent scoped cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-policy-sampling-budget-cleanup-windows.json) verifies 2,277 current source inputs, thirty installation inventories empty, twenty-one recorded physical container IDs absent, nine host bridges absent and thirty-six generation table scopes absent. The standalone readback namespace and attempt inventory are collected. Test-private directories, disposable tags and verified unreferenced superseded images are collected; the exact current trusted agent, current executables, useful caches, source and evidence remain. Cleanup remains Partial solely because the three historical temporary paths whose deletion was automatically rejected as `blocked by policy` still exist; none was retried through another tool. Full M0-M6 remains active, including full public protected hierarchy and exact-source liveness, the startup investigation, credentials, scoped keys, redacted audit and all M4-M6 runtime/release gates. SecretInjection remains unadvertised.

## TSLab initialization and whole-runtime context completion

- The [dependency diagnosis](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-tslab-bind-order-diagnosis.json) verifies that pinned TSLab 1.0.19 starts its receive loops before awaiting all five binds. The [fixture adaptation](tslab-initialization.md) moves the unchanged bind barrier before the readers, records the upstream commit, registry integrity, exact before/after hashes and Apache-2.0 notice, and refuses unknown input or conflicting metadata. Both [deferred-socket regressions fail on the exact published source](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-tslab-bind-order-initial-model-regression.json) and [pass unchanged after adaptation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-tslab-bind-order-model-validation-windows.json); idempotency and three refusal-without-mutation guards pass. Those are model results. The original f79409c S3 ZeroMQ EBUSY failure remains preserved.

- An initial [full API attempt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-tslab-bind-order-initial-api-runc-windows-docker.json) instead stops after 19 passing groups at the unchanged missing-dispatched-context assertion, with Complete final cleanup. Source analysis finds that whole-runtime stop publishes a context Failed/Complete transaction before its source sandbox cleanup transaction. The instantaneous sandbox state was not captured. The worker now publishes the same context/run outcomes after actual runtime, child and network collection and the durable source Complete observation. The unchanged work scan retains collected sources with unfinished contexts; its existing file-backed recovery test passes on both platforms. No test assertion, deadline, resource limit or absence requirement is relaxed. Initial strict and runtime records are retained separately.

- Final [Windows validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-tslab-bind-order-validation-windows.json) passes formatting, strict workspace Clippy, 219 Rust tests and every binary/example build. Final [Linux validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-tslab-bind-order-linux-build.json) passes strict checks, 240 Rust tests, both musl executables and all three images. The [script checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-tslab-bind-order-script-syntax-windows.json) pass two Python AST and two Node syntax checks. The thirteen [final actual local contracts](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-tslab-bind-order-backend-regressions-windows.json) retain twelve passed commands and one failed API command, with 111 accepted groups and Complete cleanup. [Six actual languages](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-tslab-bind-order-native-languages-runc-windows-docker.json) (18 groups) and the [driver capability probe retest](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-tslab-bind-order-language-probe-runc-windows-docker.json) (5) pass. The unchanged full [API/SDK/CLI suite](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-tslab-bind-order-api-runc-windows-docker.json) accepts 27 groups, including the original missing-dispatched-context assertion, then fails when Python's exact-language check finds Go absent. Its Rust SDK loop exercises the five advertised languages; it is not an all-six-language client pass. Current all-four-client/all-six-language acceptance remains unaccepted. Independent [final image inspection](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-tslab-bind-order-image-inspection-windows-docker.json) confirms the exact adapted source with Node v24.22.3, TSLab 1.0.19 and ZeroMQ 6.8.0. It does not establish every possible startup interleaving.

- A [separate current-source driver probe](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-tslab-bind-order-probe-first-language-probe-runc-windows-docker.json) fails after three accepted groups when Go identity/replay hits the existing 15-second bridge deadline; its 30,283-millisecond diagnostic includes collection. Go is withheld and cleanup is Complete. A [same-parameter observed retest](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-tslab-bind-order-probe-retest-observations-windows.json) passes all five probe groups with the same source, images, language set, limits and deadlines. The subsequent full API run again finds Go absent after worker restarts. The cause remains unconfirmed; one successful retest does not repair this recurrence. An invalid observer attempt that did not drain subprocess pipes concurrently is retained separately, excluded from product results, and its exact unused task volume is positively collected.

- The [immutable 1bad6c2 runtime archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-tslab-bind-order-ci-45722060303-archive.json) verifies 239 source files and twenty passed records; both runc/gVisor API suites complete 28 groups. The [separate S3 archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-tslab-bind-order-ci-45722060354-archive.json) verifies 233 source files and two passed records, including 31 API groups. All cleanup is Complete. These results accept the previous immutable source, not this later context/dependency increment. [Exact workflow observations](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-tslab-bind-order-previous-ci-status.json) retain the terminal handles.

- The [1bad6c2 network archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-tslab-bind-order-ci-45722060438-archive.json) verifies 226 immutable source files and twenty-four records with Complete cleanup. Both runtimes pass fully protected effective-policy (13), worker-held policy (15) and public policy update (16) groups. Public creation still fails private child readiness before any accepted group or execution; startup samples contain 25 runc and 26 gVisor observations of published private readiness expiry. The prior budget adjustment does not establish full five-level liveness. The actor now emits at most eight [numeric renewal-window diagnostics per controller epoch](worker-network-policy.md), after successful publication or before preserving the same failure. No lease, margin, native/readiness predicate or lifetime is extended. Exact exchange timing and current-source hosted acceptance remain pending; these logs are not durable audit.

- [Independent scoped cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m2-tslab-bind-order-cleanup-windows.json) checks 5,658 source inputs across the initial and final captures, 72 empty installation inventories, twelve empty language-fixture attempt inventories, 56 exact physical IDs absent, 18 host bridges absent and 72 generation table scopes absent. Both standalone readback namespaces and both image-inspection attempts are collected. Disposable tags and verified unreferenced superseded task images are collected; the current trusted agent, executables, useful caches, source and evidence remain. Cleanup is Partial because four temporary paths whose deletion was automatically rejected as 'blocked by policy' still exist, including eleven model scratch files; none was retried or collected through another tool. Full M0-M6 remains active, including protected public hierarchy, credentials, scoped keys, redacted audit and actual M4-M6 runtime/release gates. SecretInjection remains unadvertised.


## M3 independent security delivery

The user requested completing M3 with full native regression concentrated at stage acceptance. The new [delivery contract](m3-delivery.md) separates key/audit, credential and five-level network work. Runtime, network and S3 workflows are explicitly dispatchable/reusable; `Stage acceptance` runs all three on one candidate. Push CI retains Rust and Python repository checks. No runtime gate is inferred from portable CI.

- Added durable verifier-only API keys with read/write/execute/network permissions, all-resource or exact sandbox grants, expiry and explicit revocation. Retained resource ownership is resolved before access; constrained collection queries cannot disclose unrelated resources. Only bootstrap administration manages keys, provider credentials or audit. Nondefault policies in root/child create bodies also require network permission. Public SSE bodies and actual WebSocket controls recheck durable authority without cancelling the underlying execution.
- Added ordered, append-only redacted audit. State/cleanup/dispatch/revision observations are recorded in the same SQL transaction using whitelisted columns; HTTP returns remain separate observations. Snapshot pagination freezes an upper sequence so audit reads cannot extend an export indefinitely. SQL triggers do not claim protection against a trusted database administrator. Schema 14 migration retains historical durable domain data.
- Added the Rust credential crate, explicit private host master-key provisioning, XChaCha20-Poly1305 storage with identity/version authentication, zeroized owned plaintext, keyed fingerprints, expected-revision replay/conflict handling and pending/revoking public intent. The broker component checks origin/method/path, pins an independently authorized address, rechecks asynchronous resolver output, disables redirects and retries, removes reflected secret headers and terminates revoked streams. Actual loopback HTTP component tests are distinct from transparent/native acceptance. SecretInjection remains unadvertised; TLS interception, substitution modes, production authority wiring and native convergence remain required.
- Current [Windows validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-security-foundation-validation-windows.json) records exact source hashes, commands and results. The [first failed run](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-security-foundation-initial-validation-windows.json) retains the outdated schema-version assertion, which was corrected to version 14 without changing domain acceptance conditions. The final formatted/lint-clean workspace passes 235 Rust tests and 26 Python SDK tests. M3 is still incomplete.
- The archived [f707 network reports](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-stage-f707-network-diagnosis.json) verify 215 distinct immutable inputs: both public policy-update gates pass 16 groups with Complete cleanup; both public-creation probes fail before an accepted group. Eight bounded renewal timings per runtime show four-to-five-second exchanges crossing the previous private publication fence. The actor now reserves measured exchange cost before scheduling renewal, retaining the ten-second native lifetime, one-second publication margin and every readback predicate. Its scheduling regression is synthetic; full five-level native acceptance is pending.
- f707's [runtime](https://github.com/mark0-cn/GoldenHoop/actions/runs/45733502082) and [S3](https://github.com/mark0-cn/GoldenHoop/actions/runs/45733501977) workflows have completed successfully. The pre-existing bounded RPC-transport diagnostic remains observability only and does not itself prove a Go transport repair. No additional full language/backend rerun is used as a prerequisite for implementing the remaining M3 features.

The security-foundation checks create no Docker resources; file-backed security fixtures close their stores and confirm their temporary roots are absent. Source, validation evidence and useful build caches are retained. Four previously documented temporary paths remain policy-blocked and were not retried through any tool; global cleanup remains Partial for that historical reason.

A focused `creation_only` dispatch now runs the unchanged full five-level public creation/recovery contract on both runc and gVisor, retaining image preparation and scoped collection while skipping unrelated network suites. It is an increment-specific diagnosis, not M3 stage acceptance; default Stage acceptance still runs every network suite. The first security increment afadfc4 passes both hosted portable CI jobs (run 45739785118).

## M3 TLS forwarding and bounded native snapshots

- Added actual HTTP/1.1 and HTTP/2 TLS frontends with SNI/authority agreement, upstream certificate verification, bounded handlers, request preparation and socket collection. The generation-fenced binding authority rechecks asynchronous packet and resolver results. Operator-owned exchange endpoints cannot be selected through workload URLs; redirect following and automatic retries remain disabled. Receiver tests exercise bearer/basic/custom-header and path/query/header/body replacement, large streaming bodies and encoded reflected-header removal. These are component tests with synthetic packet witnesses, not transparent container acceptance.
- Schema 15 persists encrypted per-sandbox CA signing material, public-only trust reads, an installation-pinned master-key check and a durable missing-CA refusal marker. Runtime Complete observations retire encrypted credentials and private signing material in the same transaction. Those durable-domain tests use synthetic runtime observations and do not establish native collection. SecretInjection remains unadvertised until real runtime wiring and deployment probes pass.
- The [focused native reports](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-renewal-cost-diagnosis.json) verify 228 immutable source files at 7eeda22. runc creation accepts zero groups; gVisor accepts the initial actual root/child capability-probe group, then fails a later public operation. Both clean up completely. Measured exchanges still cross the old publication fence, so earlier scheduling alone is not accepted as a liveness fix.
- Protected policy inspection now selects the four exact owned tables from two bounded native ruleset dumps around the original native text lease sample. The same source, Ethernet, destination, policy, interface and timing predicates run before and after; no lifetime, resource or acceptance condition is relaxed. An independent captured-source regression caught an initial incorrect family assumption before publication; [the initial failure](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-native-snapshot-source-family-initial-regression.json) remains separate from corrected checks. [Actual CLI observation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-native-snapshot-io-windows-docker.json) confirms supported single-ruleset JSON behavior in a disposable inet namespace, with Complete collection; this local kernel still lacks bridge-family support.
- Repository verification is recorded in [Windows validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-tls-snapshot-validation-windows.json). The initial idle-SSE deadline failure and unrelated incomplete test-profile setup are retained separately. Revoked observer collection no longer waits indefinitely for audit I/O. Earlier Windows/Linux aggregates are explicitly retained as pre-source-family-correction evidence, not current native acceptance.
- This increment's five scoped native-CLI probe containers are collected and their absence verified. [Cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-tls-snapshot-cleanup-windows.json) retains useful current images/caches and separately records the four historically policy-blocked temporary paths. Full M0-M6 remains active; M3 still requires transparent container credential forwarding, convergence, actual deployment probes, five-level network liveness and the final combined stage gate.

## M3 native credential implementation and independent gates

- Implemented private per-binding/provider staging, zeroized control frames, actual socket original-destination/source checks, allocation-owned IPv4/IPv6 redirects and the existing protected TCP ingress. The original source, Ethernet, host/private destination and hierarchy predicates remain required. Process-local packet witnesses check fresh native lease state separately from immutable sandbox/source deadlines; exact DNS source/address authority cannot borrow another domain's shared IP. Configured credential ports explicitly refuse unmatched origins/methods/paths; other ports retain their existing packet path.
- Added a durable-ack audit queue and schema 16 idempotent delivery receipts. Dispatch waits for committed acknowledgements and rechecks revocation after asynchronous audit work. Audit distinguishes dispatch intent from actual response/body observations. Rotation, revocation and policy changes collect the exact old controller, retain the workload, and apply a fresh private snapshot. Durable controller history refuses replacement snapshots on a process that could retain old upstream sockets. Migration fixtures now remove newly introduced schema objects when constructing old versions; all existing payload/history preservation assertions remain intact.
- Added explicit private worker credential configuration, named exchange trust, an actual untrusted-UID HTTP/TLS deployment probe, public-CA methods and credential methods in the Rust SDK, CLI and both Python clients. Failed credential probes withhold SecretInjection independently of accepted networking. No missing probe or component-only result advertises support. The new focused `credential_only` workflow exercises the production API/worker/datapath, independently owned TLS receiver, rotation, revocation, exchange and all clients. Default Stage acceptance retains every existing runtime/network/S3 gate and adds this credential contract.
- [Actual native redirect readback](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-credential-redirect-readback-windows-docker.json) passes three groups in a private namespace, including both families and changed-source/destination/order/hook refusal, with Complete container collection. Captured native rules feed an independent portable regression. Initial Windows CRLF/interface/mutation fixture failures remain separate. These mechanism results do not establish full transparent runtime acceptance on this host, whose bridge-family prerequisite remains unsupported.
- The [75ae999 native failure diagnosis](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-snapshot-numeric-diagnosis.json) verifies 242 immutable inputs and preserves both failed/Complete creation records. Both stop at initial policy verification, distinct from the earlier renewal-expiry failures. The combined dump omitted the previous main-table `--numeric` flag; [actual ICMPv6 comparison](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-native-policy-json-numeric-differential-windows-docker.json) confirms the symbolic/numeric difference. The earlier claim that the flag was restored was incorrect: the actual call site remained unchanged in 718359d. The subsequent source audit and correction below supersede that claim.
- Current [Windows validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-native-credentials-validation-windows.json) passes formatting, strict workspace lint, 253 Rust tests and 29 Python SDK tests. Updated native scripts pass syntax checks and the workflow passes actionlint; neither is native execution. Initial migration-fixture failures remain separate. All task-created native-CLI namespaces are collected. One failed schema fixture's exact directory was independently identified, but [automatic approval review rejected its native PowerShell removal](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-native-credentials-failed-fixture-cleanup-windows.json) as `blocked by policy`; it was not retried. Global cleanup remains Partial for five historical/current blocked paths. M3 is not yet accepted; full M0-M6 remains active.

## M3 adversarial native acceptance cases

- The production credential contract now also requires separate workload sources and distinct public CA certificates to resist forged sandbox headers, named TLS forwarding through the owned DNS source and refusal of an unbound name sharing the same address, and worker recovery with the same workload/CA but collected old controller epochs. A TLS stream must produce at least thirteen one-second frames across native lease renewal before revocation, then the test independently requires controller absence and receiver-side socket collection. Packet deny must prevent both exchange resolution and receiver arrival. A delayed exchange is released only after applied revocation and old-controller collection, and must never reach the approved forwarding endpoint.
- These remain acceptance cases, not claimed native passes. Four changed native scripts pass Python syntax checks. [Receiver fixture health](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-adversarial-credential-receiver-fixture-health-windows-docker.json) checks actual HTTP, both TLS families and chunked replacement in a disposable private namespace; [DNS fixture health](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-credential-DNS-fixture-health-windows.json) checks both record families over UDP and TCP on host loopback, with the helper process collected. Neither standalone fixture self-test establishes a production capability. Focused five-level run 45758076390 and credential run 45758081224 target the immutable production implementation at 718359d; the additional cases require subsequent exact-candidate stage acceptance. No full runtime/language/S3 regression has been dispatched while these features are still changing.

## M3 exact-source numeric snapshot correction

- The [five-level archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-native-45758076390-archive.json) verifies 255 immutable inputs per runtime; the [credential archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-native-45758081224-archive.json) verifies 257 each. All four attempts fail before public availability with `native effective policy differs`, and all four complete native/fixture cleanup. The [source audit](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-numeric-omission-source-audit.json) establishes that the promised flag was absent from the actual Linux manager call site in 718359d. This increment adds `--numeric` there, without changing any structural predicate, lease lifetime, resource limit or acceptance deadline. It also verifies the configured owned credential redirect in both combined snapshots and refuses missing, changed or unexpected ingress before publishing packet authority.
- [Windows checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-snapshot-numeric-native-validation-windows.json) pass format, strict lint, 253 Rust tests and 29 Python SDK tests. The changed Linux-only path passes [strict all-target Clippy](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-snapshot-numeric-native-linux-lint.json). Those results do not establish supported-host availability; corrected native gates remain required before M3 can be accepted. The Windows/Linux portable CI at 718359d passed independently. No temporary service container was created by the cache-only Linux check, and useful build caches remain retained.

## M3 symbolic native snapshot compatibility

- Numeric snapshots at f9f5ba5 pass portable CI, but [five-level](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-native-45759500114-archive.json) and [credential](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-native-45759504497-archive.json) runs all fail before availability at the immutable Ethernet floor, with Complete collection. The [diagnosis](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-policy-display-diagnosis.json) verifies 255/258 source inputs per runtime. A separate [actual private-namespace differential](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-ether-type-json-numeric-differential-windows-docker.json) shows that the tested nft 1.0.6 serializes the symbolic Ethernet types `ip`, `arp`, `ip6` as numeric values 8, 1544, 56710. These values are not added as accepted wire-protocol aliases.
- Combined snapshots now retain the same symbolic form as the original immutable-floor reads. Only the exact captured ICMPv6 code spelling `no-route` is canonicalized to zero in the main-policy verifier. The [unchanged native display assertions fail before the fix](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-policy-symbolic-initial-native-regression-windows-docker.json) and [pass eight groups after it](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-policy-symbolic-native-regression-windows-docker.json), including static/DNS/deny policies in both display forms, timed staged DNS, and actual widened-policy refusal. Those are private inet structure checks, not protected-host readiness. Both helper namespaces were collected completely. A retained pair of actual captures backs a portable regression that also refuses changed codes and broadened sets.
- [Current Windows verification](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-symbolic-policy-validation-windows.json) passes format, strict lint, 254 Rust tests and 29 Python SDK tests. The canonical fixture also passes the seven policy-readback tests; [Linux all-target strict lint](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-symbolic-policy-linux-lint.json) covers the Linux-only snapshot path. No lease, publication margin, resource limit, runtime family or acceptance deadline changes. M3 remains pending real protected five-level/credential and combined Stage acceptance. Operator setup, private configuration, binding/rotation/revocation and explicit public-CA trust are documented in [M3 delivery](m3-delivery.md).

## M3 actual credential lifecycle and protected renewal

- At 729d219, both actual network capability probes publish availability. The [immutable network archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-native-45761611254-archive.json) verifies 255 source inputs per runtime. Runc passes six groups including five distinct public levels, ancestor changes, pause/API restart/resume, worker replacement and uncertain-allocation refusal; the complete gate still fails after the replacement worker's probe loses child readiness. GVisor passes the capability-probe group, then public bootstrap fails. A measured 5,799 ms renewal crosses a 5,667 ms private publication window. Both retain Complete cleanup. Fully protected renewals now reuse the same exact snapshot/text-lease/snapshot verification instead of repeatedly reading each table separately. All floors, DNS-source checks, native expiry, original lifetime, margin and resources remain required.
- The [credential archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-native-45761615407-archive.json) verifies 258 inputs per runtime; networking is independently accepted, while SecretInjection is correctly withheld. The [diagnosis](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-credential-lifecycle-renewal-diagnosis.json) finds that policy commit deleted the freshly installed credential table and later readback refused its absence. The [independent actual manager regression](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-credential-manager-before-fix-native-regression-windows-docker.json) observes the table present before installation and missing immediately afterward. The [same regression after correction](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-credential-manager-native-regression-windows-docker.json) passes six groups: exact redirects, weakened-rule/DNS-port refusal, retention across install/apply/quarantine, removal refusal while the actual bridge exists, and actual table absence only after independent bridge removal. Both collect their private namespaces. A separate initial fixture-name failure remains preserved; its native identity precondition was corrected without relaxing assertions.
- Policy commits now verify and retain credential ingress. The removal batch is confined to the existing bridge-absent collection path and correlates the owned descriptor before mutation and absence afterward. The default native host gate includes this manager lifecycle regression. [Windows checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-renewal-credential-lifecycle-validation-windows.json) pass format, strict lint, 254 Rust and 29 Python tests; [Linux validation and debug binary build](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-credential-manager-linux-debug-build.json) pass format and strict workspace all-target lint. These private component results do not establish protected forwarding or current hierarchy acceptance. The workflow passes actionlint. [Scoped cleanup](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-credential-manager-fixture-cleanup-windows-docker.json) verifies both disposable debug fixture tags and all their containers absent, preserving useful compiler caches. Full combined Stage acceptance and M3 completion remain pending.


## M3 upstream source comparison and bounded renewal

- The user requested a direct OpenSandbox comparison. [Source investigation](opensandbox-egress-investigation.md) pins upstream 067a138cdaacce3f829fffb411acfc4001feefca and distinguishes ordinary OUTPUT interception from Fast Sandbox gateway DNAT, INPUT enforcement using the conntrack original target, atomic policy updates, revision acknowledgements, readiness, transport retirement and documented runtime limits. GoldenHoop already matches its owned bridge in inet hooks; the upstream veth warning is not diagnosed as our cause. No source or interface floor is removed.
- At 3ab2c94, the [five-level native archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-native-45764223875-archive.json) verifies 255 inputs per runtime: runc accepts one group before settlement fails; gVisor accepts four before private lease-gated diagnostics fail. The [credential archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-native-45764227899-archive.json) verifies 258 inputs per runtime: both pass the independent network probe but the ordinary-UID credential client times out during its first TCP connect. The receiver records no corresponding request. All four runs confirm Complete resource collection. A restored NAT table is therefore not credential packet acceptance.
- Fully protected renewals now reuse their already verified before/after observations for the final receipt, reducing the former repeated per-table process sequence to seven native calls. Each sample still verifies the main policy/revision, every immutable floor, any credential redirect, exact bridge/source/destination binding, dynamic sets and independent native lease. The original lifetime, ten-second maximum, timing deduction, resources and five-level publication predicates are unchanged. Read-only startup capture retains owned-generation packet counters during the failing credential probe; diagnostic capture never grants authority or substitutes for receiver/audit proof.
- The [private inet packet contract](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-credential-packet-windows-docker.json) passes six actual IPv4/IPv6 TCP cases through redirect-only, main-policy and immutable-destination-floor phases with exact SO_ORIGINAL_DST and ordinary-UID/no-effective-capability observations. Bridge-family floors and the production credential broker are explicitly outside this component proof. The [current actual manager contract](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-upstream-renewal-manager-native-windows-docker.json) passes all six lifecycle/readback groups. Both collect their exact containers and networks. The host native workflow now includes the packet contract and absence checks.
- [Windows verification](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-upstream-alignment-validation-windows-recheck.json) passes format, strict workspace/all-target lint, 254 Rust tests and 29 Python SDK tests. [Linux format/lint/build](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-upstream-renewal-linux-debug-build.json) validates the changed protected renewal code. The initial Windows workspace run had a store error after the SSE revocation assertion; its [failed record](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-upstream-alignment-validation-windows.json) is retained, and [the focused six-test security diagnostic](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-upstream-security-http-diagnostic-windows.json) plus the unchanged full recheck pass. This is not evidence of a diagnosed root cause for that initial store error. Python AST and actionlint checks pass. M3 remains pending focused supported-host five-level/credential gates followed by one complete Stage acceptance.


## M3 native interface diagnosis after upstream comparison

- The exact d369cec candidate passes [portable Windows/Ubuntu CI](https://github.com/mark0-cn/GoldenHoop/actions/runs/45768433512). Its [five-level archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-native-45768490676-archive.json) verifies 255 inputs per runtime: gVisor passes all eight groups, including five public levels, policy mutation, paused/API restart/resume, worker replacement and uncertain dispatch handling, with Complete collection. Runc passes the first four groups, then the replacement worker's deployment probe cannot confirm owned workload bootstrap. Its retained 63 renewal records are all published, with maximum exchange 3,793 ms. The native runc gate remains failed; one successful runtime does not complete the milestone.
- The [credential archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-native-45768495201-archive.json) verifies 258 inputs per runtime. Both still fail the first actual HTTP TCP connect, keep SecretInjection withheld, and confirm Complete collection. Both retained read-only probe captures show valid IPv4 source-floor traffic while all credential DNAT counters remain zero; the receiver records only startup. This localizes failure before proxy delivery but does not yet establish which interface the inet hook sees.
- A separately owned, trusted diagnostic helper now installs only counter statements scoped to the actual probe source and its two target ports, at bridge/inet prerouting, input and forward hooks. It records bridge, veth and total counts without adding a verdict, NAT, mark, permission or production fallback. Each table carries the attempt owner marker; cleanup checks that ownership, deletes exactly those names, confirms both families absent, and collects the exact helper container. Always-run workflow checks include the observer label. The [actual local lifecycle check](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-counter-observer-lifecycle-windows-docker.json) confirms refused setup leaves no observer table or helper behind; local bridge-family support is not inferred from that negative check.
- Bootstrap errors now retain their original codes/retry semantics while identifying fixed stages such as deny readback, source binding, endpoint placement, protected recovery and policy authority confirmation. All prior acceptance predicates and deadlines remain unchanged. The [upstream comparison](opensandbox-egress-investigation.md) also records Classic upstream's default retention of established connections and its explicit dropEstablished option, so its default policy-tightening semantics are not mistaken for GoldenHoop's collection contract.
- [Current Windows checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-packet-identity-diagnostic-validation-windows.json) pass format, strict lint, 254 Rust and 29 Python tests. [Linux all-target strict lint](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-packet-identity-diagnostic-linux-lint.json), Python AST and actionlint pass. No temporary service image was created by that cache-only Linux check; the actual local observer lifecycle confirms its helper and intended tables absent. Focused native interface/bootstrap diagnosis remains required before Stage acceptance.


## M3 cancellation, receiver topology and bounded recovery readback

- At a6dce68, [Windows CI](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-ci-a6dce68-windows-failure.json) and the [runc credential image build](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-native-a6dce68-runc-build-failure.json) reproduce the same idle-SSE post-revocation store failure. The [new deterministic cancellation regression](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-memory-acquire-before-fix-windows.json) loses the actual meta table before the fix, matching SQLx 0.9.1's documented single-connection in-memory acquisition cancellation behavior. The [same test after correction](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-memory-acquire-after-fix-windows.json) retains the original installation through 32 abandoned acquisitions. Only Store::memory disables the cancellable health-check await and idle/lifetime retirement; persistent WAL connections retain their existing settings.
- An [intermediate full check](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-memory-cancellation-validation-windows.json) retains database state but exposes missing revocation audit: the suspended response body can hold the only pool connection while the wrapper waits for authorization/audit on that same connection. The wrapper now polls that pending body while checking authorization, buffers at most one frame, and emits it only after successful authorization. Denial drops the source before the bounded audit write. The original 500 ms authorization/audit bounds and two-second revocation assertion remain. The existing test now also holds the still-authorized idle stream open for 1,300 ms across repeated checks. The [focused security suite](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-revoked-idle-source-after-fix-windows.json) passes all six groups.
- The [a6dce68 credential archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-native-45772144261-archive.json) verifies 258 source inputs for its gVisor artifact; runc never reaches this gate because of the build failure above. The owned observer confirms actual bridge-family ingress on the veth and inet prerouting ingress on the allocated bridge, so interface matching is retained. It sees traffic at priority -400 while the protected -210 destination floor and later credential NAT do not receive it. This is consistent with Docker's documented direct-container RAW protection, rather than proof that the credential rule should match an unverified interface. The receiver fixture now uses its own internal network with no published host ports: the guest's initial TCP must enter the transparent proxy before forwarding, and the trusted host broker re-originates the receiver connection. Workload networks, source floors, original-target checks and the same two exact receiver exceptions remain unchanged. This fixture correction still requires actual supported-host HTTP/TLS acceptance. Discarded direct-receiver diagnostic helpers and their owned containers/networks were collected; they are not accepted capability evidence.
- The [a6dce68 creation archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-native-45772153153-archive.json) verifies 255 inputs per runtime. Runc accepts six groups before a replacement probe loses recovered binding confirmation; gVisor accepts one before protected creation stops settling. Both confirm Complete collection. Attachment, expected-state and static binding inspection repeated per-table inventory/read processes, including many calls for one recovery receipt. These paths now reuse the original per-table ownership/shape verifiers over one bounded native dump; binding inspection validates two complete samples, including the entire deny table, every floor and credential ingress. Original bridge/port identity, expiry and dispatch deadlines remain. Positive inventory absence is separate from malformed/ambiguous state, while the fully protected snapshot parser still requires every floor. Quarantine's exact captured symbolic ICMPv6 code-zero spelling is normalized; other codes and broadened sets remain refused.
- [Final Windows checks for this increment](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-batched-recovery-validation-windows.json) pass format, strict workspace/all-target lint, 259 Rust tests and 29 Python SDK tests. [Linux strict lint and current debug binary build](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-batched-recovery-linux-debug-build.json) pass. The [actual current manager lifecycle](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-batched-recovery-manager-native-windows-docker.json) passes six groups, and the [actual policy/lease contract](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-batched-recovery-policy-native-windows-docker.json) passes ten, including native expiry and widened-rule refusal. All component fixtures confirm collection. Both successive owned debug fixture tags were [collected](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-batched-recovery-debug-fixture-cleanup.json), preserving useful compiler caches. Python AST and actionlint pass. Earlier lint-only failures were corrected by moving the test module after the implementation, without suppressing lint. Supported-host five-level and production credential acceptance remain pending before the one full Stage run.

## M3 bounded deployment-probe convergence

- The exact 691ab81 candidate passes both portable CI platforms. Its [five-level archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-native-45779412901-archive.json) verifies 257 inputs per runtime: gVisor accepts all eight groups, while runc accepts six and then its replacement-worker probe times out waiting for a child. The retained startup samples positively show repeated parent private-publication expiry, followed by child pause/fence/recovery cycles. All native resources are collected. This is a liveness failure, not evidence that deadlines or ancestor requirements should be relaxed.
- The [separate credential archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-native-45779407076-archive.json) verifies 260 inputs per runtime. Both accept the independent network probe, but neither admits the credential HTTP/TLS client. Runc rejects work while the sandbox is not Running; gVisor observes the controller's transient unpublished lease during reconciliation. Both correctly withhold SecretInjection and confirm Complete collection. Consequently these records do not test delivery through the corrected internal receiver network.
- Deployment readiness now treats only active, unexpired, desired-Running transient reconciliation errors as pending within the existing readiness budget. Ownership conflicts and terminal states still fail. Every readiness result still requires actual Running state and the same private native dispatch authority. Credential convergence now also checks Running/desired Running before client admission. Admission retries use one idempotency key, and admission plus execution share the original 35-second execution budget; the 90-second binding budget, actual command limits, network lease, publication margin and resource limits are unchanged. Positive exit/stdout/HTTP/TLS/audit and collection assertions remain required. Fixed stage context identifies future failures without publishing credential contents.
- [Windows checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-bounded-probe-readiness-validation-windows.json) pass formatting, strict workspace/all-target Clippy, 259 Rust tests and 29 Python SDK tests. [Linux strict workspace/all-target lint](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-bounded-probe-readiness-linux-lint.json) passes without creating an image tag or service container. Focused native delivery and hierarchy liveness remain unaccepted; full regression remains reserved for Stage acceptance.

## M3 sampled renewal receipt and private socket diagnosis

- The [54fb412 credential archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-native-45784125442-archive.json) verifies 260 inputs per runtime. Both now admit the actual ordinary-UID credential client, which immediately receives a connection reset while reading the first HTTP response. Both receivers record startup only. All resources are collected and SecretInjection remains withheld. This supersedes the earlier connection-timeout symptom; it does not yet identify which ingress check closes the socket.
- Fully protected renewal now returns the receipt from its own complete native postflight. The driver retains actual runtime/provider/endpoint checks before and after the exchange, original source/destination/configuration/revision/lifetime validation, the complete native preflight and postflight, and one additional independent full read after provider reobservation. It intersects both privately anchored deadlines. This removes six duplicate native reads from the former sixteen-call renewal sequence without changing the native ten-second maximum, absolute expiry, resource limits, five-second private request bound or one-second publication margin. Initial apply and policy replacement retain their existing path.
- Private retirement diagnostics contain seven saturating socket counters and the last original port only. They distinguish unavailable original destination, source/port refusal and HTTP transport entry/failure, without exporting addresses, request contents, headers or provider material. The worker reads them before retiring its exact controller. These observations never grant authority or replace receiver/audit/collection evidence, and the controller emits no extra stdout/stderr into its strict framed channel.
- [Windows verification](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-renewal-sampled-receipt-with-ingress-validation-windows.json) passes format, strict workspace/all-target lint, 259 Rust tests and 29 Python SDK tests. The subsequent counter increment adjustment is Linux-only and passes [final Linux format/lint/build](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-renewal-sampled-receipt-with-ingress-linux-final-build.json) and all 26 [changed-crate Linux regressions](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-renewal-sampled-receipt-linux-egress-tests.json). The current [actual manager contract](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-renewal-sampled-receipt-with-ingress-manager-native-windows-docker.json) passes six groups; the [policy/lease contract](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-renewal-sampled-receipt-with-ingress-policy-native-windows-docker.json) passes eleven, including protected-renewal refusal with incomplete floors and unchanged basic-lease state. All fixtures confirm collection; the exact [final debug tag is absent](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-renewal-sampled-receipt-final-debug-fixture-cleanup.json). Initial formatting/deprecation and executable-build-lock failures are retained separately and corrected without lint suppression.
- Experiments with multiple native list commands on fixture nftables 1.0.6 did not yield reliable multi-table output; no such query path was added to production. Their private namespaces/containers are collected. Supported-host hierarchy liveness and credential forwarding remain pending; the full acceptance suite remains a single Stage gate after focused functionality is accepted.

## M3 original-destination ABI correction from upstream implementations

- Following the user's instruction to consult comparable projects, the [comparison](opensandbox-egress-investigation.md) now includes pinned mitmproxy and Envoy implementations plus Linux's actual IPv4/IPv6 original-destination handlers. The kernel copies a family-specific sockaddr without reducing optlen. GoldenHoop passed sizeof(sockaddr_storage), then required a smaller exact family length, so a successful native observation was rejected. Mitmproxy passes the exact family size; Envoy does not apply that incompatible length requirement. The [primary-source record](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-original-destination-upstream-comparison.json) preserves revisions and hashes.
- Six [actual private inet connections](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-original-destination-optlen-native-windows-docker.json) confirm that valid IPv4 and IPv6 original targets retain returned length 128. The [exact-family check](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-original-destination-exact-optlen-native-windows-docker.json) passes the same six phases and confirms 16/28-byte reads match the valid address bytes. Both collect all fixtures. The Rust adapter now supplies that exact size while retaining strict family/length/source/original-target/policy/lease checks; there is no local-address fallback or relaxed identity condition. The earlier argument-name error is retained separately with Complete cleanup.
- [Linux format, strict workspace/all-target lint and changed credentials/egress crate tests](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-original-destination-optlen-linux-validation.json) pass. This increment changes a Linux-only socket call and adds native diagnostic assertions; whole-platform regression remains at Stage acceptance. The obsolete 4613870 credential-only run was cancelled while still building, because its source is known to contain the ABI defect; cancellation is not a test pass. The independent 4613870 five-level run continues. The corrected production HTTP/TLS/audit/rotation/collection gate remains required before M3 can be accepted.

## M3 actual hierarchy acceptance and response completion auditing

- The [4613870 hierarchy archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-native-45787821888-archive.json) verifies 257 immutable source inputs per runtime. Actual runc and gVisor both pass all eight public creation/hierarchy groups, including five levels, root mutation without replacement, pause/API restart/replay/resume, replacement worker reprobe/recovery, failed provisioning and complete subtree collection. This accepts the focused hierarchy fix with unchanged leases, deadlines and resources.
- The [18231e5 credential archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-native-45789087221-archive.json) verifies 260 inputs per runtime and Complete cleanup. Both ordinary-UID probe clients succeed with the exact expected stdout; actual HTTP and TLS receiver logs confirm injection. The independent probe still fails before accepting any public credential groups. Local real-TLS testing identifies missing terminal response audit; forwarding alone is not capability acceptance.
- [Before the framing correction](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-fixed-body-audit-before-fix-windows.json), actual H1 response consumption leaves BodyCompleted missing. The [initial framing fix](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-fixed-body-audit-after-framing-fix-windows.json) passes H1/H2 nonempty responses. The expanded [bodyless regression](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-empty-body-audit-before-fix-windows.json) then reproduces the same issue for HTTP 204. The [final correction](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-empty-body-audit-after-fix-windows.json) passes eight H1/H2 exchanges covering nonempty, zero length, 204 and HEAD while retaining upstream certificate/host/SNI refusal. The broker confirms upstream EOF, waits for durable audit and rechecks authority; it preserves streaming and never grants authority from a response status/header. [Hyper/reqwest primary source comparison](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-response-stream-upstream-comparison.json).
- [Windows focused validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-body-completion-audit-validation-windows.json) passes format, strict workspace/all-target lint and 14 credentials tests. [Linux focused validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-body-completion-audit-validation-linux.json) passes format, the same strict lint and 101 credentials/egress tests. Linux validation is cache-only and creates no service or image tag. The prior [portable CI](https://github.com/mark0-cn/GoldenHoop/actions/runs/45788996166) passes both platforms at 18231e5. Whole-platform functional regression stays at Stage; the corrected production credential gate is still required.

## M3 upstream HTTP2 feature alignment

- At ad8746a, [portable CI](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-response-audit-ci-45792180039-failure.json) and both [native image builds](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-response-audit-native-45792226952-build-failure.json) fail the new TLS regression with 502. Native credential tests are skipped; [always-run collection checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-response-audit-native-45792226952-build-status.json) pass. No native credential capability is accepted. Twenty local isolated-crate repeats pass but do not reproduce the workspace feature composition.
- Explicitly enabling the workspace reqwest HTTP2 feature [reproduces the same failure locally](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-workspace-http2-tls-before-fixture-correction-windows.json), identifying HEAD at the upstream-H2 fixture. Its raw Hyper service sends a nonempty HEAD response; Axum implements the necessary body suppression independently. The corrected fixture preserves representation length and sends no HEAD data. Credentials explicitly enables upstream HTTP2, and the fixture now asserts that every received request is actually H2. No production authority/receipt condition or success assertion is relaxed.
- The [same focused TLS case passes](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-workspace-http2-tls-after-fixture-correction-windows.json). [Final Windows checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-explicit-upstream-http2-validation-windows.json) pass format, strict workspace/all-target lint and all 14 credentials tests. [Final Linux checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-explicit-upstream-http2-validation-linux.json) pass the same checks and tests plus ten actual upstream-H2 regression repeats. The zero-size EOF guard accepts empty data frames, requires actual EOF, and retains 200-ms authority checks while waiting. Native credential acceptance and the final complete Stage gate remain pending.

## M3 accepted credential deployment probe and valid public policy fixture

- [Portable CI 45793757297](https://github.com/mark0-cn/GoldenHoop/actions/runs/45793757297) passes on Ubuntu and Windows at a3aad35. The [native archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-native-45793827102-archive.json) verifies 260 source inputs per runtime. Actual runc and gVisor both accept the ordinary-UID HTTP/TLS receiver, durable DispatchIntent/UpstreamResponded/BodyCompleted observations and correlated collection; both publish SecretInjection. Each accepts one group, then the public source fixture is refused with the existing compiler error that domain targets cannot qualify ports. Cleanup is Complete. This is a fixture-input failure, not complete credential acceptance.
- The fixture now gives numeric IPv4/IPv6 targets the same two exact ports and gives DNS names their supported port-free rule form. Credential destination/method/path/port and immutable administrator-floor enforcement remain unchanged. The existing production compiler regression and Python AST validation pass.
- [Workflow actionlint and focused validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-valid-domain-fixture-cache-validation-windows.json) pass. Credential-only runs can cache the three already-built prerequisite images under all Rust source/Cargo/agent/fixture Dockerfile input hashes, OS and architecture; the cache is saved before functional tests so a test failure does not force recompilation of unchanged Rust inputs. It contains no generated provider material or running resources. Full Stage and creation-only runs always build their prerequisites through the original path. Cached prerequisites never replace any actual native credential test, runtime observation or cleanup check.

## M3 explicit empty domain ports in the public wire contract

- The [aa8d52c native archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-native-45795889842-archive.json) preserves one accepted credential deployment-probe group on each runtime, 260 exact source inputs per artifact and Complete cleanup. Public source creation is still refused: removing the unsupported qualifier also omitted the required ports JSON field. The [failed-step log](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-native-45795889842-runc-failure-log.json) retains both runtime failures.
- The fixture now sends explicit empty ports arrays for domain rules, while retaining the same two exact numeric-address ports. [Concrete generated rules checked against the public NetworkRule schema](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-credential-policy-wire-input-validation-windows.json) have all required fields and no unknown fields; the old missing field is reproduced. The production wire type and policy compiler remain unchanged. [Portable CI 45795768157](https://github.com/mark0-cn/GoldenHoop/actions/runs/45795768157) passes both platforms at aa8d52c.
- The focused prerequisite cache is positively present (63,892,880 bytes) under the exact Rust-input key, ready for the harness-only correction. It does not replace any native functional result; complete credential acceptance and full Stage remain pending.

## M3 worker-owned credential capability projection

- The [3cc4f33 archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-native-45797862835-archive.json) verifies 260 inputs per runtime and Complete cleanup. Both probes pass, but the first schema-valid public source creation fails closed: the worker passes SecretInjection to the native Docker profile even though the verified host broker implements that capability. The same worker already projects its Artifacts and IsolatedSessions responsibilities after validating the full composed profile.
- A [focused pre-fix regression](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-host-credential-projection-before-fix-windows.json) reproduces the extra native requirement. The shared projection now checks the entire original request against the composed profile first, then removes only the host-supplied SecretInjection requirement before Docker admission. It retains NetworkPolicy for the protected bootstrap projection, all workload limits and every unsupported native requirement. It neither adds a native capability nor changes any lease/packet/identity predicate. The [corrected regression](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-host-credential-projection-after-fix-windows.json) passes positive projection and refusals for missing publication, feature ceiling, unavailable profile and unimplemented snapshot support; the original request is unchanged.
- Initial test checks incorrectly expected UnsupportedCapability for a feature-ceiling refusal; the existing production contract returns Forbidden. These failed assertions are retained separately, and only their expected code is corrected. [Final Windows checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-host-credential-projection-validation-windows.json) and [final Linux checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-host-credential-projection-validation-linux.json) both pass format, strict workspace/all-target lint, three control-library tests and all six authorization/audit/transport security tests. Full native credentials and final Stage remain unaccepted.
- Actionlint passes after the prerequisite key also includes .dockerignore. The [previous focused run](https://github.com/mark0-cn/GoldenHoop/actions/runs/45797862835) successfully loads both exact cached image bundles and skips duplicate image compilation while still running the real native contracts. This Rust correction appropriately changes that cache key; full Stage continues to use fresh prerequisite builds.

## M3 public credential source creation and strict readiness convergence

- [Portable CI 45799766173](https://github.com/mark0-cn/GoldenHoop/actions/runs/45799766173) passes both platforms at 895add9. The [native archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-native-45799816412-archive.json) verifies 260 inputs per runtime and Complete cleanup. Public source creation with explicit NetworkPolicy/SecretInjection now succeeds. Initial bindings become Active at their expected revision. Runc additionally accepts the actual transparent HTTP/TLS injection group (two groups total); gVisor stops before that group (one total). A subsequent command is refused while its sandbox is still Unknown with the reason that network policy requires fresh worker confirmation. Active binding metadata is not a Ready observation. The [failed-step log](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-native-45799816412-failure-log.json) preserves the exact boundary.
- The credential fixture now requires actual lease-gated diagnostics to report the same sandbox Running, desired Running, and a running/unpaused native workload before returning an Active binding. This is inside the existing ninety-second convergence deadline; no budget is extended. Revocation confirmation still requires applied Revoked and independent old-controller collection. The [syntax/source review](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-credential-active-ready-input-validation-windows.json) creates no services or bytecode and does not claim native functional acceptance. Full credential execution, rotation, revocation and the final Stage gate remain pending.

## M3 owned system resolver integration

- The [912d40e native archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-native-45801742834-archive.json) verifies 260 exact source inputs per runtime, twelve passed groups each and Complete cleanup. IPv6, bearer/basic/custom header modes, all four substitutions, authenticated exchange, stable CA across API restart and Python sync/async, CLI and Rust credential loops now pass. Both stop at the first named origin: libc getaddrinfo fails and the owned DNS upstream sees no questions. The [exact failed-step log](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-native-45801742834-failure-log.json) is retained.
- [Pinned Moby source](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-system-resolver-upstream-comparison.json) confirms the embedded resolver rewrite. The existing accepted standalone owned-resolver component explicitly mounts its configuration, but public Rust creation did not. Protected creation now obtains the gateway from a fresh owned-network observation, prepares only public DNS configuration in the owned trusted bundle, and mounts its exact content-addressed file read-only at /etc/resolv.conf before start. Plain none-network creation keeps its existing path.
- A network-none trusted Rust utility requires isolated root, uses a temporary file plus non-overwriting atomic persistence, syncs data/directory, and verifies owner, regular-file type, exact content and 0444 mode on reuse. It refuses links or changed cache data. There is no shell interpolation, new credential input or per-workload provider material. These public configuration files reuse the existing installation bundle cache, which is collected by the existing confirmed bundle cleanup. Each temporary helper retains the existing labels, resource limits, deadline and confirmed removal.
- Creation/recovery/start inspection requires exactly the trusted agent mount and the resolver file mount, both read-only volumes from the same bundle. The configured subpath and DNS server must match the independently observed network gateway. Actual endpoint checks reuse the provider sample already required; no extra provider read is added to policy renewal. Ownership, source floors, DNS grants, private leases, workload limits, dispatch and collection predicates remain unchanged.
- [Actual local mount semantics](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-resolver-subpath-layout-native-windows-docker.json) establish that Docker reports the volume root in Mounts.Source and the file in HostConfig.VolumeOptions.Subpath; inspection uses both. A UID1000 guest reads the exact bytes and cannot overwrite them. The [current Rust helper component](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-resolver-rust-helper-native-windows-docker.json) repeats the utility successfully twice, reads its exact hashed file through the real read-only mount and confirms write refusal. It is explicitly a GNU diagnostic image, not accepted musl/runtime capability evidence. All containers, volumes and its exact debug tag are absent; compiler caches remain.
- [Windows checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-owned-system-resolver-validation-windows.json) pass format, strict workspace/all-target lint and 35 changed agent/core/docker tests. [Linux checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-owned-system-resolver-validation-linux.json) pass the same checks and 40 tests, including real filesystem atomicity and strict mount mutations. The public bootstrap contract now independently requires both exact read-only mounts. Python AST passes. Full production named DNS/TLS, subsequent credential groups and final Stage still require hosted native acceptance.

## M3 owned DNS routing confirmed and bounded private failure stages

- [Portable CI 45806770007](https://github.com/mark0-cn/GoldenHoop/actions/runs/45806770007) passes both platforms at 3ee7c18. The [native archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-native-45806879959-archive.json) verifies 263 source inputs per runtime; both retain twelve accepted credential groups and Complete cleanup. The ordinary named request now reaches the owned DNS upstream, demonstrating that system-resolver routing is effective. Libc still receives no usable answer. The exact failing native phase is not yet known; the [failed-step log](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-native-45806879959-failure-log.json) and upstream observations are preserved. No named-origin or later credential group is accepted.
- Private ingress retirement observations can now include a bounded DNS diagnostic only after a DNS attempt. It contains saturating attempt/error counts, the last fixed enum stage, a typed ErrorCode and elapsed milliseconds. It includes no names, addresses, answers, URLs, request contents, credentials or raw errors. It uses the existing private correlated inspection response and worker retirement event, emits no unframed manager stdout/stderr and never grants authorization, a lease or collection. Before any DNS request the optional field is omitted, retaining the original eight-field component observation.
- [Windows validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-private-dns-stage-validation-windows.json) and [Linux validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-private-dns-stage-validation-linux.json) pass format, strict workspace/all-target lint and 79/87 egress tests respectively. Only diagnostic fields and fixed phase assignments are added; DNS installation, reply deadlines and every native readback remain unchanged. The next focused native run is required to identify the actual response/install refusal. The full Stage gate remains deferred until complete credential acceptance.
- [Read-only local cleanup inventory](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-system-resolver-local-cleanup-inventory-windows.json) confirms every current diagnostic container, volume and debug image object is absent. Five earlier temporary directory deletions remain blocked by automatic approval with blocked by policy and are not retried. Useful compiler caches, source and validation evidence remain.

## M3 final live-owner diagnostic collection

- [Portable CI 45810921398](https://github.com/mark0-cn/GoldenHoop/actions/runs/45810921398) passes Ubuntu and Windows at b559f0d. The [native archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-native-45811013094-archive.json) verifies 263 source inputs per runtime, twelve accepted groups on each and Complete cleanup. Both still fail the first named origin. The new DNS field is absent from the retained observations because fallback cleanup replaces the live worker before its final held session can be inspected; earlier rotation observations do not represent that final owner. These runs do not identify the failing DNS stage.
- Credential cleanup now attempts normal authenticated termination of only this attempt's recorded public sandboxes while the original API and worker are alive. The original pre-cleanup journal has already been persisted. Up to 64 fixed-schema retirement observations are retained separately so final events survive process-log truncation. A diagnostic failure leaves the test result unchanged and continues the existing maintenance fallback and independent physical absence checks. No production code, lease, DNS deadline, resource allowance or acceptance assertion changes.
- [AST and source review](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-live-owner-diagnostic-harvest-input-validation-windows.json) pass without bytecode or services. The next native run must supply the missing stage; full credential acceptance and Stage remain pending. This harness-only increment reuses the exact existing prerequisite image key while executing all actual credential and collection checks.

## M3 libc dual-stack resolver patience

- [Native run 45814109303](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-native-45814109303-archive.json) verifies 263 source inputs per runtime, twelve accepted groups each and Complete cleanup, including normal live-owner termination. Its final DNS observations report successful completed installations with zero errors: runc records five attempts and a final 795 ms resolution, gVisor three attempts and a final 988 ms resolution. The controller is not failing its three-second install deadline. Libc still reports EAI_AGAIN because the one-second resolver setting cannot reliably cover two serialized A/AAAA native transactions.
- An [actual ordinary-UID libc experiment](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-libc-serialized-dns-latency-native-windows-docker.json) uses a network-none loopback server with 800 ms per answer. With timeout:1 attempts:1, getaddrinfo fails with the same EAI_AGAIN after 3110 ms; with timeout:5 attempts:1 it returns both expected addresses after 1681 ms. Both labeled containers are confirmed absent; no images, networks or volumes are created. [Pinned glibc and Cilium sources](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-client-dns-patience-upstream-comparison.json) distinguish client response waiting from server policy installation and confirm glibc's five-second resolver default.
- The owned resolver file now uses timeout:5 attempts:1, and independent actual bootstrap inspection requires those exact bytes and corresponding content hash. This changes client patience only. The controller's install/upstream deadlines, finite native lease, grant expiry, native readback, workload execution budget and resource limits are unchanged. The raw compressed A/AAAA wire regression also exercises the fixture's real mixed address/domain policy and private-address exceptions.
- [Linux format, strict workspace/all-target lint and all 284 Rust tests](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-serialized-dual-stack-resolver-validation-linux.json) pass. [Windows format, strict lint and all 262 Rust tests](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-serialized-dual-stack-resolver-validation-windows.json) also pass. Its initial [240-second compiler-watchdog expiry](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-serialized-dual-stack-resolver-windows-initial-timeout.json) is preserved; the successful workspace rerun limits compiler concurrency. Python AST validation passes. Full native named credentials and subsequent groups remain required before Stage acceptance.

## M3 complete focused credential acceptance

- [Portable CI 45816298556](https://github.com/mark0-cn/GoldenHoop/actions/runs/45816298556) passes Ubuntu and Windows at 055696d. The [native credential archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-native-45816391918-archive.json) verifies 263 immutable source inputs per runtime. Runc and gVisor each pass all twenty groups. Named DNS/TLS and shared-IP binding refusal now pass, followed by distinct-network/header/CA isolation, worker restart with stable encrypted CA and workload identity, a TLS stream across native renewal followed by physical revocation/socket collection, packet deny before private exchange and late-exchange refusal after applied revocation.
- The same gate retains actual deployment publication, IPv6, bearer/basic/custom header modes, every bounded substitution, authenticated HTTPS exchange, rotation, API restart and all four SDK/CLI flows. Provider values are absent from durable binding/CA/audit metadata and public reports. Both artifacts independently confirm native table/bridge absence, empty owned container/network/volume inventories, collected old controller IDs, fixture collection and temporary-directory removal. No failed predecessor is promoted to a pass.
- The five-second client-wait correction resolves the reproduced DNS incompatibility without extending any native installation, grant, lease or execution bound. The remaining M3 gate is one complete combined Stage run on the exact candidate, covering runtime, every network boundary and S3 artifacts. M3 is not yet marked complete. M4-M6 remain unchanged.
- A subsequent attempt to delete the task-created duplicate public-source comparison JSON was rejected before process creation by automatic approval with blocked by policy. It is retained without retry/bypass, alongside the five earlier blocked temporary directories. No such local deletion failure is native collection evidence.

## M3 first combined Stage audit: exact collision error context

- [Stage 45819216563](https://github.com/mark0-cn/GoldenHoop/actions/runs/45819216563) at 18204b1 exposes an old assertion in the exact DNS port-collision contract on both runtimes. The [retained gVisor record](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-native-45819216563-network-ipv4-runsc-dns-recovery-runsc.json) verifies 202 immutable source inputs, ten accepted groups and Complete collection. Actual original-port restoration, unchanged workload identity and no execution all pass. The collision is correctly refused with BackendUnavailable and its newly contextualized fixed message; the old test requires only the former short message. Production source adds the recovered-binding and DNS-socket phase prefixes. The old controller and all owned resources are independently confirmed absent. Later checks in that contract remain unaccepted until retest.
- The assertion now requires the same typed code and the entire exact current two-context message. It does not accept an arbitrary suffix/substring. [Captured-input validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-exact-contextual-dns-collision-input-validation-windows.json) reproduces the old rejection, accepts the actual current error, and rejects a wrong code, the obsolete short message and additional unrelated text. Every quarantine, no-port-reselection, no-workload-replacement and collection assertion remains unchanged. No Rust source or production deadline changes.
- The independent first-Stage runtime/S3 jobs continue; the corrected exact candidate must still complete a green combined Stage. Ten component documents now describe the implemented public/worker composition and accepted M2 baseline rather than retaining obsolete global unavailability claims. All 154 local links in that prose pass, and historical raw evidence remains unchanged. [Read-only local cleanup inventory](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-final-local-cleanup-policy-inventory-windows.json) confirms the new libc experiment has no remaining containers and records all six policy-blocked temporary paths without retry.

## M3 complete Stage audits and relative-lifetime renewal regression

- The [first complete Stage archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-native-45819216563-archive.json) contains forty source-verified reports, all with Complete collection. Both full runtime/API suites and S3 API pass (28, 28 and 31 public API groups), alongside host prerequisites; only the two obsolete DNS collision-message assertions fail. The [second complete Stage archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-native-45821299993-archive.json) at fe644bf contains 63 source-verified reports, all with Complete collection. Sixty-one pass, including all twenty credentials, eight public hierarchy, eleven exact DNS recovery and every preceding packet/source group on each runtime. Both final destination suites fail after 51 groups with InvalidState: original DNS lifetime is absent. Neither failed overall Stage is accepted.
- This is a real compatibility regression in the earlier renewal optimization: basic Renew was routed through construction of the stronger public EffectivePolicyReceipt. Private relative-lifetime DNS configurations have a valid original monotonic deadline but intentionally lack an absolute expiry and cannot mint that public binding receipt. The valid basic operation was incorrectly refused once Ethernet/source/destination floors were all present.
- The shared protected renewal now returns its fully verified native observation, sample and conservative monotonic deadline. Basic Renew publishes only the observation after the same complete pre/post native checks and still-live sample-budget check. RenewPolicy separately validates the original absolute lifetime before mutation and validates the full receipt again before publishing its lease. Failure leaves the manager fenced. Both retain the optimized native command count, ten-second native maximum, original DNS deadline, exact scopes, packet/expiry readback and publication constraints. No absolute expiry is synthesized and no weaker native path is selected.
- Two additional composed native cases require successful relative-lifetime basic renewal with all three guards and the same ten-second maximum, no binding/lease receipt fields, strict refusal of public RenewPolicy without the original absolute expiry, a fenced subsequent basic renewal, and actual quarantine before recovery. Existing destination traffic/translation/DNS/ownership/collection assertions remain. Component-only prerequisite evidence does not claim those new composed cases. [Pinned etcd TTL response comparison](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-basic-renewal-ttl-upstream-comparison.json) is interface evidence only; its lease extension semantics are not imported.
- [Windows checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-basic-versus-policy-renewal-validation-windows.json) pass format, strict workspace/all-target lint and all 262 Rust tests; [Linux checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-basic-versus-policy-renewal-validation-linux.json) pass the same checks and all 284 tests. Python AST passes. The corrected actual composed destination gates and a green combined Stage remain required. Archive verification maps absolute source paths only from this repository's exact GitHub checkout prefix, then checks the immutable Git blob hash; original report bytes and every reported fingerprint remain unchanged.

## M3 third Stage: separate execution completion from sandbox collection

- [Stage 45828225604](https://github.com/mark0-cn/GoldenHoop/actions/runs/45828225604) at 590b951 exposes a preexisting race in the gVisor full API fault-injection case. The [source-verified report](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-native-45828225604-agent-runsc-api-runsc.json) verifies 290 inputs, thirteen accepted groups and Complete final cleanup. The next case deliberately stops its worker and calls docker kill. Its execution becomes Failed/Complete and pending session input becomes Unknown, but the immediate sandbox read still correctly reports Failed/Pending while whole-runtime collection completes separately. The test mistakes execution cleanup for completed sandbox removal. Exit 137 with oom_killed=false is the intended kill, not evidence of spontaneous resource failure. Earlier two full gVisor API stages pass all 28 groups; none of those passes replaces this failed result.
- The test now shares its existing 25-second execution-wait budget with the final sandbox collection observation. Every sampled sandbox must remain Failed, and Complete must be observed within that same budget before the original/all matching container IDs are independently checked absent. Pending is never accepted as collection, queued input must still be Unknown and never replayed, and no runtime/resource/lease/deadline allowance is extended. At most 64 state-change samples retain the positive transition. No production source changes.
- [AST and captured-race input review](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-runtime-loss-collection-wait-input-validation-windows.json) passes and preserves the original native report hash. Pinned Moby source and the Docker API explicitly distinguish not-running from removed wait conditions, supporting the separate observation requirements. A corrected exact full Stage is still required; the ongoing third-Stage native destination checks continue independently. Rust remains the 590b951 implementation already passing Windows/Linux format, strict lint and all 262/284 tests.

## M3 original native-context refusal in the new regression case

- The third-Stage [runc destination report](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-native-45828225604-network-ipv4-runc-destination-runc.json) verifies 87 inputs, 52 groups and Complete cleanup. Its new positive relative-lifetime basic-renewal case passes with all guards, the ten-second maximum and no public binding fields, confirming the production compatibility fix. The next new negative assertion incorrectly expects the deeper Manager's missing-DNS-expiry error. The actual control entry rejects the request earlier with InvalidState: bind original native lifetime before policy inspection. That original-context gate returns before Manager renewal or native mutation. This is a new test-expectation defect; production code is unchanged.
- The corrected negative case pins that exact outer code/message, then requires a fresh full native basic renewal with unchanged revision, all three guards, identical source/destination/Ethernet digests and the same maximum. Public binding/lease fields must remain absent. An unsupported public projection must not invalidate an independently valid basic lease; the earlier proposed fencing/quarantine expectation does not apply before this entry gate. Genuine admitted policy-renewal failures retain their existing fencing behavior.
- [Captured-input and source-order review](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-original-native-context-refusal-input-validation-windows.json) accepts the actual original-context error and rejects a wrong code and the incorrect deeper error. Both Python contracts parse. The fourth Stage at db947e9 continues its independent API convergence checks; a new exact complete Stage is required for the corrected negative case. No timeout, resource limit, original lifetime, authorization or runtime code is changed in this increment.
- Pre-dispatch source review distinguishes immutable source/destination descriptor hashes from Ethernet's raw observation hash, which includes live counters. The new case compares the immutable identities, requires all three fresh fully verified guards and a valid Ethernet observation hash, and does not require mutable counters to stay constant. This changes no production readback or authorization condition.

## M3 shared failed-runtime collection observation

- The fifth-Stage [gVisor API record](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-native-45835775577-agent-runsc-api-runsc.json) verifies 290 inputs and Complete final cleanup, then records the same observation race in the earlier PID-pressure case after seven groups. Its original one-GiB/128-task boundary is intact. The runtime exits with code 2 under pressure; actual die/destroy events are recorded. Execution is Failed/Complete while the independently stored sandbox observation is still Failed/Pending. This is correctly classified as runtime failure and removal, never successful command cancellation. The immediate sandbox-completion assertion again samples before the durable Complete update.
- Both failed-runtime callers now use one helper that requires Failed throughout, positive Complete within the caller's original total wait budget, and the existing independent physical-absence checks. The session-loss caller retains 25 seconds; PID-pressure retains 40 seconds shared with execution waiting. No call retries a failed workload or changes memory, CPU, task, native lease or runtime limits. Up to 64 state-change samples retain the actual convergence. Other context tests retain their stronger existing ordering: lifecycle stop durably completes source collection before publishing whole-runtime context completion.
- [AST, captured-input and lifecycle-order review](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-shared-runtime-collection-wait-input-validation-windows.json) passes. This fixes the second caller of the already diagnosed execution-versus-sandbox observation mistake; production Rust remains unchanged from 590b951. Full exact Stage acceptance remains required, including the corrected destination projection case and full gVisor API regression.

## Historical M3 outer CI watchdog diagnosis and correction

- The fifth Stage runc network job exceeded its forty-minute outer Actions budget after cold image compilation and 38 groups in the final destination contract. Its [diagnosis](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-outer-ci-watchdog-diagnosis.json) preserves the cancellation and Unknown cleanup; this run remains failed. The gVisor network sibling completed all 76 destination groups.
- The routed job budget is now sixty minutes to include cold builds and final collection. [Metadata validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-ci-watchdog-metadata-validation.json) proves every other workflow byte, all step commands/conditions, all Rust/test/image/SDK inputs and Cargo inputs match candidate 24e313a. Actionlint 1.7.12 passes; no functional deadline or finite native lease changes.
- At this correction, the sixth Stage 45839996451 was still running on the original stricter forty-minute wrapper. Acceptance required that exact run to finish green and all 63 source-verified reports to confirm Passed and Complete collection. This watchdog correction cannot turn a failed or interrupted contract into a pass.

## M3 accepted: complete combined Stage

- [Stage 45839996451](https://github.com/mark0-cn/GoldenHoop/actions/runs/45839996451) at 24e313aeacb646d067f61a993794f588d02796c3 passes all seven jobs. Its [archive](evidence/m3-native-45839996451-archive.json) retains all 63 original reports, verifies every reported source fingerprint against the immutable candidate and confirms every report Passed with Complete collection. All raw report SHA256 values are rechecked in the [final audit](evidence/m3-stage-acceptance-final-summary.json); absolute source paths are mapped only from the exact repository checkout prefix.
- runc accepts 28 full public API groups, 13 exact DNS recovery groups, 13 effective-policy groups, 15 worker-policy groups, 16 public policy groups, 8 five-level hierarchy groups, 20 credential groups, 54 source groups and 76 destination groups. The destination report explicitly contains both new relative-lifetime basic renewal and strict original-context refusal and preserved-basic-lease cases. All other retained packet, frontend, IPv6, Ethernet, agent, file/context, probe and collection suites also pass.
- runsc accepts 28 full public API groups, 13 exact DNS recovery groups, 13 effective-policy groups, 15 worker-policy groups, 16 public policy groups, 8 five-level hierarchy groups, 20 credential groups, 54 source groups and 76 destination groups. The destination report explicitly contains both new relative-lifetime basic renewal and strict original-context refusal and preserved-basic-lease cases. All other retained packet, frontend, IPv6, Ethernet, agent, file/context, probe and collection suites also pass.
- S3 retains all 31 actual public API/client/recovery groups plus its storage contract. [Windows checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-basic-versus-policy-renewal-validation-windows.json) pass format, strict workspace/all-target lint and 262 Rust tests; [Linux checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-basic-versus-policy-renewal-validation-linux.json) pass the same checks and 284 tests. [Portable CI 45839704069](https://github.com/mark0-cn/GoldenHoop/actions/runs/45839704069) passes both platforms. All runtime, image, SDK, test and Cargo inputs are identical to the accepted Stage candidate. The only workflow change is the [verified outer CI watchdog budget](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-ci-watchdog-metadata-validation.json), from 40 to 60 minutes plus its comment; every workflow step and condition is byte-identical. The accepted Stage itself ran under the stricter original 40-minute wrapper. Final milestone edits contain documentation/evidence and that isolated CI metadata correction.
- Earlier complete Stage attempts remain [failed historical records](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-stage-history-summary.json): forty reports preserve the obsolete exact-message assertion, 63 preserve the real relative-lifetime renewal regression, and later attempts preserve the gVisor API execution-versus-sandbox collection races in session-loss and PID-pressure callers and the new regression test's initially incorrect refusal-layer expectation. The fifth runc network job also exceeded its outer forty-minute CI watchdog during the final destination suite; its [diagnosis](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-outer-ci-watchdog-diagnosis.json) preserves the cancellation and Unknown cleanup. Their independent passing results are not substituted for the green final Stage. Full M3 acceptance is now complete; Firecracker/KVM, Kubernetes and M4-M6 remain unaccepted under the unchanged roadmap.
- New local experiment containers are confirmed absent, and every final native report confirms Complete collection. The [local inventory](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-final-local-cleanup-policy-inventory-windows.json) retains five old temporary directories and one small duplicate public-source JSON after automatic approval rejected deletion as blocked by policy. None was retried or bypassed. Source, validation evidence, deliverables and useful build caches remain.
- [Milestone delivery verification](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-final-milestone-verification.json) checks all 355 raw reports from the six complete Stage attempts directly against the staged Git blobs, including the original failed/Unknown results, plus all six archive indexes and the final acceptance summary. The final archive digest matches the summary; Windows line-ending conversion cannot silently alter delivered native bytes. All local documentation links pass.

## M4 first increment: KVM observations and private VMM API

- Added the Rust goldenhoop-firecracker crate with an actual fixed-device KVM probe, explicit prerequisite outcomes and no runtime capability publication. Successful probing creates and drops only an empty VM descriptor; unsupported hosts return a distinct CLI refusal. Local Windows/WSL observations do not provide KVM hardware.
- Added peer PID/UID and same-connection instance/version verification before native changes; bounded complete HTTP exchanges; typed NotSent/Rejected/Uncertain outcomes; no automatic mutation retry; redacted errors and nonretryable ambiguous results. Bound operations cover machine/boot/root/vsock configuration, start/pause/resume and full state/memory snapshot requests. Restore is explicitly paused; image trust, compatibility, authority rotation and actual collection remain driver requirements.
- [Windows checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-kvm-api-component-validation-windows.json) pass format, strict workspace/all-target Clippy and 267 tests; [Linux checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-kvm-api-component-validation-linux.json) pass the same checks and 295 tests. Six Linux groups exercise actual Unix sockets and peer credentials with controlled HTTP fixtures, including wrong identities/states, explicit refusal/redaction, EOF, false acknowledgements, declared/chunked oversize and both timeout phases. Five shared groups check shapes, invalid inputs and actual host/CLI refusal/readiness. These are component tests, not guest-runtime acceptance.
- [Pinned upstream evidence](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-firecracker-upstream-comparison.json) records Firecracker v1.18.0 source eaf83bb718a559d324613d566eaf776b31a62340, API/jailer/vsock/snapshot hashes and the official x86_64 release archive digest. Linux KVM API documentation confirms version12 and descriptor lifetime; the production probe neither forks nor passes its VM descriptor.
- Added a manual Firecracker prerequisites workflow that compiles the actual Rust probe, requires real Linux/root KVM without a software fallback, and preserves source-fingerprinted results on failure. Its empty-VM test cannot accept jailer, guest execution or snapshots. [M4 delivery](m4-delivery.md) retains every remaining image, lifecycle, public integration, disk/memory snapshot, identity, template and full-stage gate; M4-M6 remain unaccepted. No existing public runtime/capability is changed by this component crate.

## M4 native KVM prerequisite query correction

- The [first native archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-45859682866-archive.json) preserves one failed report at dcfdbe2, all 21 source fingerprints verified and Complete descriptor/process collection. Actual Linux/root opened /dev/kvm but returned no numeric API version. Both portable CI jobs at [45859439715](https://github.com/mark0-cn/GoldenHoop/actions/runs/45859439715) pass; that does not establish the missing positive KVM branch.
- [Rust VMM/Linux source comparison](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-kvm-ioctl-zero-argument-upstream-diagnosis.json) identifies a missing third zero argument in the original libc ioctl call. The correction explicitly supplies zero, preserves API 12 and real empty-VM creation, adds errno observations and separates syscall failure from unsupported numeric versions. A new actual /dev/null ENOTTY regression confirms no API/runtime support is fabricated from query failure. No other ioctl call in the workspace omitted its third argument.
- [Windows validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-kvm-ioctl-zero-argument-validation-windows.json) passes format, strict workspace/all-target lint and 267 tests; [Linux validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-kvm-ioctl-zero-argument-validation-linux.json) passes the same checks and 296 tests. Source fingerprints match the corrected inputs. The original native errno was not recorded, so it is not reconstructed. A fresh source-bound native prerequisite is required before any positive hardware conclusion. Full M4 remains incomplete.

## M4 actual KVM prerequisites accepted

- [Native run 45862682399](https://github.com/mark0-cn/GoldenHoop/actions/runs/45862682399) at 0e026e0d3ca39dddbd7436f4ba827f0fc9731cde passes actual fixed-device API 12 and empty-VM descriptor creation/collection. All 21 fingerprints match the immutable candidate in the [archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-45862682399-archive.json); its raw bytes are retained and hash-verified. The first failed native query remains a failed historical record. No module, permission, runtime or hardware check was bypassed.
- The [component/prerequisite summary](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-control-kvm-prerequisite-summary.json) records Windows 267/Linux 296 full Rust test passes, strict format/lint and [portable CI 45862561992](https://github.com/mark0-cn/GoldenHoop/actions/runs/45862561992) success on both platforms. Current metadata edits do not change the accepted primitive source.
- No guest has started and no Firecracker runtime/capability has been advertised. Continue [all M4 image, jailer, agent/public lifecycle, disk/memory snapshot, restore identity and template work](m4-delivery.md), then its combined real-backend acceptance. The complete M0-M6 objective remains active. Linux checks use cache-only builds and Unix fixtures positively collect their directories; no new local service containers/tags were created.

## M4 Rust guest init and private jailed bootstrap implementation

- Added a root-PID1-only Rust guest init with private guest mounts, loopback, no-new-privileges, disabled user namespaces, guest task accounting, orphan reaping and a host-CID2-only reserved-port vsock proxy. Reuses the unchanged Rust workload agent. Ordinary workload UID and agent protocol semantics remain shared with the accepted container implementation.
- Added the authenticated host vsock client and private owned jailer bootstrap. Image/tool copies use bounded streaming hashes and trusted root-owned ancestors. Generation intent precedes launch; actual VMM identity includes executable digest, UID, PID/start time, parent, cgroup and private PID/network namespaces. Process launch/EOF never imply guest success, and pidfd signaling authority follows authentication rather than trusting the PID file.
- Added the explicit microvm-rootfs image target while preserving the default agent target. Official release/kernel/config artifacts are digest-pinned. Guest disks use task-owned persistent host paths rather than /run tmpfs. Test fixture containers are export-only and ownership-scoped; source, useful caches and evidence remain.
- The first Linux full build passed 302 GNU Rust tests but refused the musl init's loopback ioctl request type. The [failed build report](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-guest-bootstrap-component-validation-linux-failed-20261126T174857Z.json) remains evidence. The [upstream/dependency comparison](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-guest-bootstrap-upstream-comparison.json) records the target ABI correction and jailer/vsock/AsyncFd contracts. Corrected full checks and the static guest image require their own results.
- Added a separate actual jailed KVM guest workflow requiring corruption refusal, true guest readiness, file/command nonce results, ordinary UID/privilege/task/no-NIC observations and confirmed process/jail/cgroup/disk collection. Portable socket tests cannot accept that gate. No public Firecracker capability is registered; all remaining M4 public lifecycle/snapshot/restore/template work and M5-M6 remain active.
- Corrected [Windows validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-guest-bootstrap-component-validation-windows.json) passes format, strict workspace/all-target lint and 269 tests. [Linux validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-guest-bootstrap-component-validation-linux.json) passes the same checks and 302 tests, then builds the static musl agent/egress/init and offline-rootfs image target. Four new actual nonblocking-socket groups cover split/buffered frames, canonical assigned-port acknowledgement, EOF/overflow, invalid descriptors and reserved-port validation; two shared guest-init groups refuse ordinary host boot and invalid budgets/configuration. The [input review](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-guest-bootstrap-local-input-review.json) verifies all 257 recorded inputs for each platform; its only subsequent build-only edit bounds Cargo concurrency to two. Cache-only builds created no service containers or image tags, and the sole unrelated local container remains untouched. Actual hardware remains a separate pending gate.

## M4 first actual guest failure and observed devtmpfs handling

- [Actual guest run 45871959877](https://github.com/mark0-cn/GoldenHoop/actions/runs/45871959877) at 1e02c67 failed guest readiness. Its [archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-45871959877-archive.json) verifies all 47 source fingerprints and retains the unmodified report. The console proves actual Linux 6.18.62 kernel boot, rootfs mounting and entry into Rust PID1 init; init refused EBUSY before agent readiness. The report's guest_started=false records the missing accepted readiness marker, not an absence of kernel execution. The corruption control refused the bad digest before VMM launch and confirmed collection. The failed boot also confirms VMM reaping and all owned jail/cgroup/disk/export fixture collection. It remains a failed hardware gate. [Portable CI 45871909422](https://github.com/mark0-cn/GoldenHoop/actions/runs/45871909422) passes both platforms.
- [Pinned OpenRC/Linux comparison](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-guest-devtmpfs-upstream-diagnosis.json) identifies the existing kernel devtmpfs mount and OpenRC's inspect/remount approach. The first generic errno did not identify the exact failing operation, so original attribution remains a hypothesis. Init now mounts proc first, reads bounded actual mountinfo, remounts only one observed devtmpfs /dev with required flags, verifies those flags and refuses foreign/ambiguous mounts. Errors now identify the initialization stage and mount target. No arbitrary EBUSY is accepted. A separate jailer PID-file race now waits on an empty pre-write observation inside the original deadline without granting signaling authority.
- [Windows checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-guest-devtmpfs-validation-windows.json) pass format, strict workspace/all-target lint and 269 tests; [Linux checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-guest-devtmpfs-validation-linux.json) pass the same checks and 309 tests. Three added mount-observation groups cover existing/absent/foreign/ambiguous/malformed states. Four actual Unix transport groups verify typed guest refusal, paused/invalid-handshake pre-dispatch refusal, truncated post-dispatch uncertainty and both deadline phases without replay. Fixture directories are positively absent afterward. Corrected immutable-source hardware acceptance is still required; full M4-M6 remain unaccepted.

## M4 private jailed guest bootstrap accepted

- [Actual KVM run 45874469518](https://github.com/mark0-cn/GoldenHoop/actions/runs/45874469518) at 36474ead1ff1a998c785cf4a9fa342e21e213179 passes all six bootstrap groups. Its [archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-45874469518-archive.json) verifies all 48 source inputs against that immutable commit and preserves the original native report bytes. [Portable CI 45874415952](https://github.com/mark0-cn/GoldenHoop/actions/runs/45874415952) passes both platforms. The [acceptance summary](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-guest-bootstrap-acceptance-summary.json) retains the first failed run and the exact implemented scope.
- Actual guest Ping traverses the authenticated VMM Unix socket and host-CID2 reserved-port vsock proxy. A random file roundtrip and successful command/stdout nonce confirm guest work beyond process/API acknowledgement. The guest command observes UID/GID1000, no-new-privileges, zero effective capabilities, pids.max256, only loopback and refused unprivileged reserved-vsock binding; named host/provider credentials and the Docker socket are absent. Host observation records VMM UID10000, private PID1/network namespaces, no-new-privileges, zero effective capabilities and seccomp mode2 in its owned limited cgroup.
- Both corrupted-kernel refusal and positive guest execution confirm VMM reaping and absent owned jail/cgroup/disks/fixtures. The export container was never executed and is absent afterward; the workflow's owned image collection step also succeeds. Local inventory finds no GoldenHoop containers or microVM fixture image tags and retains the sole unrelated Wukong container, source, evidence and useful Cargo/build/kernel caches.
- This accepts the fixed private bootstrap component, not M4 as a whole or a public runtime profile. Production Rust image preparation, per-sandbox limits/ownership, durable discovery/recovery, public driver/SDK/CLI/API lifecycle and expiry, disk/volume and memory snapshots, restore authority, immutable templates and combined retained-backend Stage acceptance remain required, followed by M5-M6. Before snapshot implementation the guest controller must be separated from the frozen workload groups so identity rotation can complete before untrusted execution resumes.

## M4 durable native driver implementation; hardware acceptance pending

- Added a Rust `RuntimeDriver`/`AgentTransport` implementation with durable installation/sandbox/generation ownership, request identity, exact resources, conservative capacity reservations and original absolute UTC/boottime deadlines. A root-only independent Rust supervisor retains actual VMM handles and console drain when a worker/caller exits. Same-intent creation reconnects to the recorded generation; handles, native sockets, process start/boot identity and artifact digests are authenticated before dispatch or collection. Mutation uncertainty remains nonretryable.
- Guest init now validates private boot generation and PID limits and reports actual enforcement through a host-CID2-only control message. CPU, memory, swap and task limits are read back; workload disks are independent. The native probe requires actual file/command work, pause/resume observations and physical collection before offering only the four implemented basic capabilities. No public Worker registration or new production profile is enabled.
- [Windows validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-lifecycle-validation-windows.json) passes format, strict workspace/all-target lint and 270 tests. [Linux validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-lifecycle-validation-linux.json) passes the same checks and 313 tests plus static musl guest/rootfs construction. Added meaningful actual process/pidfd, atomic metadata, pre-side-effect endpoint-bound and canonical boot-identity checks. [Pinned upstream comparison](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-lifecycle-upstream-comparison.json) documents OpenSandbox expiry persistence/serialization and Linux fork/cgroup ownership constraints. Local builds create no service container or image tag; useful caches remain.
- Added a separate real KVM lifecycle gate retaining the corrupt-artifact and actual guest bootstrap controls, then testing reconnect/idempotence, configurable limits, isolated disks, capacity refusal, foreign process/generation refusal, caller SIGKILL during preparation and independent paused expiry after the original service group disappears. Any later driver failure explicitly fails the whole report. This gate has not yet run at this implementation commit; the portable results cannot accept those hardware paths. Full M4 public integration, image preparation, snapshots/restore/templates and M5-M6 remain active under the unchanged roadmap.

## M4 first lifecycle hardware failure and public backend candidate

- [Actual run 45884238891](https://github.com/mark0-cn/GoldenHoop/actions/runs/45884238891) at 899ed39 fails the new native lifecycle probe after the retained six guest-bootstrap groups pass. The [archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-45884238891-archive.json) verifies all 57 inputs and preserves Failed with Complete actual collection; raw bytes and digests are retained. The supervisor identity was recorded, but VMM identity and guest readiness were not accepted. The original report omitted helper stderr, exit status and resource events, so it does not establish the cause. [Portable CI 45884174943](https://github.com/mark0-cn/GoldenHoop/actions/runs/45884174943) passes both platforms and does not override the failed hardware result.
- Added bounded private helper stderr, actual child exit status and resource event capture before physical collection. The [Linux cgroup v2 documentation](https://www.kernel.org/doc/html/latest/admin-guide/cgroup-v2.html) confirms file-cache memory accounting and observable OOM counters; memory pressure is only an unconfirmed diagnostic consideration until observed. No limit is relaxed or unsupported success inferred.
- Added an opt-in shared Worker backend boundary and Docker/Firecracker/both selection. Native configuration must match the store installation, and native-only startup avoids Docker. Shared API command/file/artifact and recovery paths use the actual native driver; every protected Docker entry point requires its explicit implementation. Global network configuration only probes and publishes the appropriate Docker profiles. Native registration still requires the actual lifecycle probe and cannot acquire unverified policy, credential, session or snapshot capabilities.
- Added a separate public actual KVM contract retaining private controls, then exercising real API/Python SDK/Rust CLI behavior, feature refusals, worker SIGKILL recovery of the same VM/execution without replay, pause/resume, artifact retention/collection and independent paused expiry. Hardware image builds can explicitly build only guest components while the separate portable CI and phase gate retain full workspace checks; the default image build still runs all checks. New hardware acceptance remains pending. Full M4-M6 scope is unchanged.
- Current combined [Windows checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-public-native-diagnostics-validation-windows.json) pass format, strict workspace/all-target lint and 270 tests; [Linux checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-public-native-diagnostics-validation-linux.json) pass the same checks and 313 tests plus actual static musl guest/rootfs construction. The [candidate review](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-public-native-candidate-review.json) verifies all 264 inputs per platform and parses all three native fixtures. The actual Windows executable exposes the three runtime modes and private config flag and exits help before store/runtime initialization. The first Windows large-enum lint refusal is retained; boxing the CLI artifact options resolves it without changing their arguments. Earlier intermediate portable reports remain historical evidence. No local task service containers or fixture image tags remain; the unrelated Wukong container and useful caches are retained.

## M4 persistent installation manager and owned process reaping

- [Native-public run 45887664380](https://github.com/mark0-cn/GoldenHoop/actions/runs/45887664380) at 6cc9a93 passes the six retained bootstrap groups and six new private groups: actual native probe, same-generation reconnect, configured limits, pause/file operations, foreign-owner refusal and independent disks/capacity refusal. It fails during the second VM's removal, whose journal reaches `vm_collected`; the [archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-45887664380-archive.json) verifies all 288 source inputs and preserves Failed with Unknown collection. Individual remaining paths/process states were not captured, so its exact residual item is unconfirmed. Public groups were not reached. Owned workflow image collection succeeds. [Portable CI 45887612540](https://github.com/mark0-cn/GoldenHoop/actions/runs/45887612540) passes both platforms.
- Added an explicit foreground Rust installation manager and authenticated private IPC. The manager holds real supervisor `Child` handles across CLI/worker exit, reaps completed children and retains ownership until actual per-VM collection. VM waits bind pidfds, recorded identity or observed owned cgroup membership. Stop acknowledgement means Pending; the manager's service parent must still observe process/cgroup/socket/marker absence. Unclean manager restart with uncollected generations is fenced pending service-parent recovery.
- The manager has separately enforced 1-CPU/768-MiB/32-task limits, eight connections and two heavy agent RPCs; its memory is reserved once in installation capacity. Existing VM and 128-MiB supervisor limits remain enforced. The native client refreshes and authenticates the manager epoch per operation without replaying an uncertain mutation. A missing manager yields an unavailable native profile and does not silently change runtime family.
- Updated actual fixtures explicitly own and wait for the manager, verify every supervisor's actual parent and capture individual path existence, actual process state/parent/cgroup and stderr before collection. Two actual Linux process tests demonstrate ECHILD with an unreaped nonchild and reject wrong start identity before a descriptor-bound wait. Focused GNU format/strict firecracker+control lint and all 31 Firecracker tests pass. Full current component checks and corrected immutable-source hardware acceptance remain pending; M4-M6 remain incomplete.
- [Windows full checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-manager-validation-windows.json) pass format, strict workspace/all-target lint and 270 tests. [Linux full checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-manager-validation-linux.json) pass the same checks and 315 tests plus static musl guest/rootfs construction. Both reports fingerprint 266 inputs. The process-parent design also follows the explicit subreaper/reaping separation in pinned containerd [shim initialization](https://github.com/containerd/containerd/blob/59228e1af476a2b67cd80319e7e7249842413a05/pkg/shim/shim.go) and [SIGCHLD handling](https://github.com/containerd/containerd/blob/59228e1af476a2b67cd80319e7e7249842413a05/pkg/shim/shim_unix.go); local tests establish the applicable Linux behavior, not a reconstructed explanation of the original residual. Corrected real KVM acceptance is still required.

## M4 manager frame-limit correction

- [Native-public run 45894594350](https://github.com/mark0-cn/GoldenHoop/actions/runs/45894594350) at ce12171 passes the six retained bootstrap groups, then fails before creating a native generation. The [archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-45894594350-archive.json) verifies all 291 source fingerprints and preserves Failed/Unknown collection. Its manager reaches Ready with an actual PID and bounded cgroup, but both probe and stop IPC fail. [Portable CI 45894252012](https://github.com/mark0-cn/GoldenHoop/actions/runs/45894252012) succeeds on both platforms; it does not replace the missing hardware result.
- The manager passed a 24-MiB-plus-64-KiB ceiling to a shared reader that rejects ceilings above 24 MiB before reading. Both ends now use the reader's shared constant. An actual Unix socket regression exchanges a stop envelope and a valid 16-MiB file envelope and verifies the ownership-bound reply. Uncertain manager transport errors explicitly disable automatic replay. Recovery also refuses to collect a still-running owned preparer and does not wait on a reused numeric PID after proving the recorded process gone.
- Fixture cleanup preserves a failed stop operation while requesting graceful drainage through its actual owned child if IPC is broken. Complete collection still requires the real parent's wait plus process/cgroup/socket/marker absence; it cannot rewrite the historical Unknown result.
- Current [Windows checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-manager-frame-validation-windows.json) pass format, strict workspace/all-target lint and 270 tests. [Linux checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-manager-frame-validation-linux.json) pass the same checks and 316 tests, including the new socket exchange, then build the static musl guest/rootfs. Each report fingerprints all 266 build inputs. All three changed Python fixtures parse; the historical native raw hash is unchanged. A new immutable-source hardware gate remains required, and the remaining M4-M6 scope is unchanged.

## M4 native expiry observation and large artifact storage

- [Native-public run 45897727960](https://github.com/mark0-cn/GoldenHoop/actions/runs/45897727960) at 01cce17 passes the six retained bootstrap and seven private lifecycle groups, including actual same-generation recovery after caller SIGKILL. The [archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-45897727960-archive.json) verifies all 291 inputs and retains Failed/Complete collection. Public groups are not reached. The paused expiry VM has its disk/jail/cgroups absent while its recorded supervisor is still a Z-state child of the manager; the manager and all remaining resources are collected in final cleanup. The original empty AssertionError does not retain a precise failing line. This run's actual Z observation does not reconstruct the earlier 6cc9a93 residual.
- The expiry fixtures previously broke their wait as soon as paths disappeared and immediately asserted process absence. Both now wait for joint path and recorded-process absence, retaining the original private expiry+10-second and public 90-second budgets. Z state remains present; a reused PID cannot authorize acting on its replacement. Bounded transition samples and exception file/line information are retained. Replaying the captured actual Z observation followed by actual-identity absence requires a second sample; an expired deadline with the same Z observation still fails. No runtime, expiry, resource limit or successful-cleanup condition is weakened. A new real native-public gate is required. [Portable CI 45897666072](https://github.com/mark0-cn/GoldenHoop/actions/runs/45897666072) succeeds for the previous immutable candidate.
- Added host-only [large artifact storage](large-artifacts.md) with installation/backend/version binding, bounded 4-MiB immutable chunks, a 16-GiB object limit and a manifest published only after chunk readbacks and whole-input SHA256 verification. The caller journals the reference before upload, stages downloads privately and fences users before collecting exactly one generation. Interrupted uploads remain unpublished and can resume; collection verifies every deletion and the final empty generation prefix. No multipart sessions, broad prefix pruning or new public runtime capabilities are introduced.
- Four actual local-filesystem groups cover a 25-MiB stream, reopen/resume, wrong lengths/digests, corruption, foreign references, independent generations and confirmed scoped collection. A controlled HTTP fault test follows object_store 0.14.2's actual S3 bulk-delete POST and rejects an acknowledgement when HEAD still observes the object. The [frozen-source RustFS/S3 contract](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-large-stream-s3-frozen-validation-windows.json) passes all 18 retained/new groups with no remaining bucket objects, no fixture volumes and confirmed container/image removal. The [earlier interoperability run](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-large-stream-s3-validation-windows.json) also passes 18 groups before the protocol-fault test correction; it is historical, not the current source-bound result.
- [Windows full checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-large-stream-validation-windows.json) pass format, strict workspace/all-target Clippy and 275 tests. [Linux full checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-large-stream-validation-linux.json) pass the same checks and 321 tests plus static musl guest/rootfs construction. These storage and portable results do not accept native lifecycle, production image preparation, snapshots/restores/templates or combined M4; M4-M6 remain incomplete.

## M4 observed supervisor OOM and bounded artifact copies

- [Native-public run 45900869982](https://github.com/mark0-cn/GoldenHoop/actions/runs/45900869982) at 9d44d42 passes the six retained bootstrap groups but fails its first private native probe before VMM readiness. The [archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-45900869982-archive.json) verifies all 293 inputs and retains Failed/Complete collection. The actual supervisor exits by SIGKILL; its cgroup records `oom=1`, `oom_kill=1` and a 134217728-byte peak at the unchanged 128-MiB limit. All owned resources are collected. This establishes OOM in this run; it does not reconstruct the unobserved cause of 899ed39. The original report lacks `memory.stat`, so its exact memory breakdown is still unknown.
- The original copy uses a 64-KiB buffer but writes the full logical image densely before its final sync. Linux also charges file/dirty cache, so the userspace buffer alone cannot bound preparation memory. The correction retains independent sparse zero regions, synchronizes written data in 1-MiB windows, requests release of completed clean ranges and applies bounded cache windows during executable/artifact hashing and readback. Full source/destination SHA256, exact logical size, create-new semantics and final sync/readback remain mandatory. Supervisor memory/PID/CPU limits, absolute TTL and readiness budgets are unchanged.
- Pinned containerd [sparse file copying](https://github.com/containerd/continuity/blob/6b78547d0862ce53f2fb3813f788d4eb296ecd3c/fs/copy_linux.go) provides a relevant preservation pattern. The [Linux fadvise contract](https://man7.org/linux/man-pages/man2/posix_fadvise.2.html) requires synchronization before dirty data can be considered for release and identifies the cache operation as advisory. These patterns guide an independently implemented Rust transfer; they do not replace actual native memory observations. Future failures retain `memory.stat` and `io.stat`, and positive private preparation records actual memory peak and OOM counters.
- Focused GNU strict Firecracker lint and the actual 16-MiB filesystem regression pass, covering exact bytes, sparse allocation, independent writes, wrong digests/lengths and refusal to overwrite. The [controlled real-kernel memory gate](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-bounded-copy-128m-validation-windows.json) copies and verifies a 1073741841-byte sparse file under an actual 134217728-byte cgroup limit. Peak memory is 5713920 bytes, OOM counters are zero, destination allocation is 69632 bytes and mutation leaves the source intact. The exact runner binary digest is matched. Its process exits 0; its owned volume is empty and container/volume/image/temp-context collection is confirmed. This is file-I/O evidence, not guest/runtime acceptance. A new real KVM gate remains required.
- Current [Windows validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-bounded-copy-validation-windows.json) passes format, strict workspace/all-target Clippy and 275 tests; [Linux validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-bounded-copy-validation-linux.json) passes the same checks and 322 tests plus static musl guest/rootfs construction. Both fingerprint 270 inputs. The controlled I/O report separately fingerprints 25 source inputs and binds the actual executed binary. Python fixtures parse. A corrected immutable-source real KVM run is still required, and full M4-M6 remain unaccepted.

## M4 private native lifecycle accepted; public fixture response correction

- [Native-public run 45904573773](https://github.com/mark0-cn/GoldenHoop/actions/runs/45904573773) at 37a3cb5 passes all six retained bootstrap and all nine private lifecycle groups. The [archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-45904573773-archive.json) verifies all 295 source inputs and preserves the overall Failed/Complete result. Actual private evidence now includes same-generation reconnect, per-sandbox resources, pause/files, foreign-owner refusal, independent disks/capacity, caller SIGKILL during preparation, paused absolute expiry with callers/service group gone, and idempotent complete collection. The recorded supervisor peak is 3776512 bytes under the unchanged 134217728-byte limit, with zero OOM counters and retained memory/IO statistics.
- Four public groups also pass: native-only startup with no Docker connection/profile, unsupported feature/network admission refusal, actual Python SDK create/file/UID1000 command work, and Rust CLI/client stdout. The next fixture call fails at its completion helper with `KeyError: operation`. The SDK already returns a plain Operation for pause/resume/terminate/artifact deletion; only create/capture responses wrap their operation. This is an assertion-helper shape error. It does not accept the remaining public recovery/artifact/expiry cases. Every owned VM/manager/fixture/export container is physically collected. [Portable CI 45904450891](https://github.com/mark0-cn/GoldenHoop/actions/runs/45904450891) passes both platforms.
- The helper now accepts the SDK's plain Operation. Each create/capture caller explicitly selects its wrapped operation; lifecycle/delete callers pass their direct result. SDK success waiting and the original 150-second budget are unchanged. No Rust, SDK, image, Cargo or workflow input changes in this correction. The preceding 275/322 full checks and 128-MiB I/O gate retain identical production inputs. A fresh complete private/public actual KVM run remains required; image orchestration, snapshots/restores/templates, combined M4 and all M5-M6 scope remain outstanding.

## M4 offline Rust image converter component

- Added an isolated [offline image converter](image-preparation.md) in Rust: bounded digest-bound archive preflight/extraction, fresh pinned agent/init assets, protected physical parent directories, fixed guest identity/configuration, offline ext4 creation and read-only filesystem checking, full disk sync/hash/readback and no-overwrite generation publication. Actual tool wait/drain and observed staging absence remain separate from operation success. Source-image programs are never executed and no source filesystem is mounted on the host.
- The [first real component run](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-converter-component-validation-windows.json) remains Failed/Unknown: the resulting workspace was actually 0770 instead of 02770, and Windows read-only exports prevented its initial temporary-directory removal. Its raw bytes are preserved. The exact retained task-created directory was subsequently scope-checked, its read-only files cleared and collection positively verified; that later cleanup does not rewrite the historical Unknown result.
- Linux documents that missing FSETID can silently clear SGID for a foreign group even when chmod succeeds. The isolated converter now requires the exact four filesystem capabilities and reads actual owner/mode/type back from descriptors; fresh assets also require one link. Scoped fixture cleanup handles Windows read-only files and refuses unrelated/reparse paths. The [corrected real contract](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-converter-fsetid-component-validation-windows.json) passes all seven groups: actual 64-MiB ext4, pinned bytes and protected ownership/02770 workspace, preserved old hardlink aliases, duplicate-generation refusal, wrong digest/path escape/absolute path/device refusals, and TERM with confirmed tool/staging collection. All owned containers, volumes, image and temporary context are positively absent. All 276 fixture source inputs match the tested candidate.
- [Windows full validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-converter-fsetid-validation-windows.json) passes format, strict workspace/all-target Clippy and 276 tests. [Linux full validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-converter-fsetid-validation-linux.json) passes the same checks and 325 tests plus static musl converter/agent/init construction. Each portable report fingerprints all 275 Rust/Cargo/image inputs. The real converter test explicitly uses local runc development mode; it does not accept production gVisor conversion. Upstream E2B/tar-rs/Linux comparisons and the gVisor virtual-versus-host-cgroup limitation are recorded in the component documentation. Production Rust image orchestration/host enforcement, actual produced-image KVM use, snapshots/restores/templates, combined M4 and M5-M6 remain outstanding.

## M4 public fault-injection synchronization

- [Run 45907404138](https://github.com/mark0-cn/GoldenHoop/actions/runs/45907404138) at aaaaaf3 passes all six bootstrap, nine private and five public groups, including actual public pause/resume. Its [archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-45907404138-archive.json) verifies all 295 immutable inputs and preserves Failed/Complete. The fault-injection setup fails to observe Running within its 25-second window. That report lacks execution-state samples, so it cannot distinguish a missed short-lived state from another execution problem; no specific runtime cause is established. [Portable CI 45907300649](https://github.com/mark0-cn/GoldenHoop/actions/runs/45907300649) succeeds on both platforms.
- The recovery workload now writes a nonce readiness marker and waits for an explicit post-restart release. The fixture requires actual Running plus guest marker readback before SIGKILL, retains at most 64 actual execution transitions, verifies the same VM/generation/execution after restart, then releases and requires exactly one side effect. The original 25-second pre-kill budget, 60-second execution wait, runtime limits and absolute TTL are retained; terminal/unknown setup states fail with their actual record. This removes reliance on catching a transient three-second task without accepting the previous failure as a pass.
- A real local Python process verifies readiness before side effects, live waiting, release, one side effect, actual exit and temporary-context collection; it does not accept native recovery. The retained Docker API recovery fixture likewise observes actual first output before stopping its worker. Pinned OpenSandbox [wait-barrier coverage](https://github.com/alibaba/OpenSandbox/blob/48347c8789202b611d2b8a184e6be260160f030f/components/execd/pkg/runtime/command_wait_linux_test.go) separates synchronization from process reaping. A fresh complete native private/public gate remains required, and no M4-M6 scope is removed.

## M4 pending execution evidence and optimized checked hardware artifacts

- [Run 45909348764](https://github.com/mark0-cn/GoldenHoop/actions/runs/45909348764) at e0781d6 passes the retained six bootstrap, nine private and five public groups, then fails the unchanged pre-kill deadline. Its [archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-45909348764-archive.json) verifies all 300 immutable inputs and preserves Failed/Complete. The newly retained execution samples show Pending with no recorded start; the guest readiness marker was not reached. This rules out treating the previous observation as an accepted short-command success, but does not identify the exact pre-publication stage. Every owned native resource is collected. [Portable CI 45909298062](https://github.com/mark0-cn/GoldenHoop/actions/runs/45909298062) succeeds on both platforms.
- The hardware workflow used unoptimized debug host binaries; the recorded supervisor artifact is about 64 MiB and its actual executable digest is revalidated across native IPC. The gate now builds optimized release API/worker/CLI/native helpers while explicitly retaining checked arithmetic and debug assertions. This follows Cargo's [production profile guidance](https://doc.rust-lang.org/cargo/reference/profiles.html); it is a build-artifact correction and a latency investigation, not proof that debug overhead caused the original Pending state. No executable authentication, readiness assertion, CPU/memory/PID limit, TTL or wait budget is removed. Production Rust/SDK/Cargo/image bytes remain identical to e0781d6.
- The fixture also retains actual service-start, Running-observation and guest-readback durations. A new exact-source gate must establish all private/public cases under the original conditions. The isolated source-export/ownership-journal work continues separately; full image orchestration, metadata/hard-manager recovery audits, snapshots/restores/templates, combined M4 and all M5-M6 remain required.

## M4 actual basic native private/public lifecycle accepted

- [Hardware run 45911958287](https://github.com/mark0-cn/GoldenHoop/actions/runs/45911958287) at cae28c8 passes all 23 groups: six guest/bootstrap, nine private and all eight public. The [archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-45911958287-archive.json) verifies all 300 immutable source inputs, retains the exact raw digest and records Passed/Complete. Actual public Python SDK/Rust CLI commands/files, pause/resume, worker SIGKILL recovery of the same VM and execution without replay, retained artifact deletion and paused expiry with the worker gone all pass. Every owned native process/path/manager/export resource and workflow image is collected.
- The checked-release supervisor artifact is 7934848 bytes. The actual recovery command reaches Running in 0.844 seconds and its guest marker readback in 1.087 seconds, within the unchanged 25-second pre-kill budget. Three worker start/restart samples are 6.115-6.316 seconds. These are actual positive observations for this optimized candidate, not a reconstruction of the unobserved stage in earlier Pending failures. Arithmetic checks, debug assertions, executable/peer authentication, CPU/memory/PID limits, absolute TTL and all success conditions remain intact. [Portable CI 45911858045](https://github.com/mark0-cn/GoldenHoop/actions/runs/45911858045) succeeds on both platforms.
- This accepts the basic opt-in local native lifecycle on the tested supported host. M4 remains incomplete: production image orchestration/actual produced disks, native initialization and hard-manager recovery audits, disk/volume/memory snapshot and restore authority, templates and combined Stage acceptance still remain. The full M5-M6 objective is unchanged. The separate source-export/SQLite image-job increment is in current local validation and introduces no advertised capabilities.

## M4 durable immutable source acquisition

- Added a separate trusted Rust `goldenhoop-images` source-acquisition service and schema-17 private image jobs. The installation/job/generation, immutable source ID and storage binding are persisted before provider writes; bounded payloads and revision CAS prevent stale owners or repeated IDs from resetting dispatch. The source carrier is never started, has no mounts/network/capabilities and must actually remain Created/PID0. A bounded first export hashes at most 8 GiB; the second streams to the existing immutable large-object store with whole/chunk readbacks. Ready requires confirmed carrier absence. Stable archives reopen independently of their source image and are explicitly collected by exact recorded generation. Uncertain creates/uploads remain fenced; the full isolated converter parent/recovery is still pending.
- [Windows full validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-source-export-validation-windows.json) passes format, strict workspace/all-target Clippy and 279 tests. [Linux full validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-source-export-validation-linux-current.json) passes the same checks and 328 tests plus the actual optimized host binary build. Both fingerprint all 308 crate/Cargo/SQL/JSON/image inputs. Ten existing synthetic downgrade fixtures now remove the new table and expect schema17; a real migration/reopen additionally retains a new image intent. The two earlier failed Linux reports are preserved: one existing positive credential fixture returns Forbidden under a five-second test lease without per-step timing, and the other reveals the inaccurate old-schema fixture; no production lease or migration check is weakened.
- The [frozen actual export contract](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-source-export-actual-windows-frozen.json) passes seven groups with Complete fresh-fixture collection and 309 exact source bindings. It independently hashes/reconstructs a 6679040-byte two-chunk archive, reads its known payload without unpacking it, confirms actual never-started placement, same-intent reopen after source-image deletion, foreign generation/backend refusal, anonymous-volume refusal and idempotent scoped collection. All its containers/volumes/images/temp context are absent. The earlier [corrected actual run](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-source-export-actual-windows-current.json) also passes seven groups; the frozen run adds exact cleanup-job inventory fencing and explicit owned job records.
- The [first actual run](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-source-export-actual-windows-first.json) retains Failed/Unknown and its exact raw bytes. Reader-created SQLite auxiliary files were observed in its remaining owned temporary directory; automatic approval rejected deleting that directory, so it is retained and not retried. Later successful cleanup concerns fresh fixture resources only. Immutable access to closed copied databases prevents those auxiliary files without changing production WAL/sync behavior; owner/context and cleanup file/line evidence are now retained. The [image preparation documentation](image-preparation.md) records these boundaries and the remaining production gVisor/host-limit/produced-disk handoff. All M4 snapshot/restore/template/native-recovery/combined-stage and M5-M6 requirements remain intact.

## M4 trusted source-to-disk parent; production runsc/KVM acceptance pending

- Added the durable Rust parent connecting child source export, two owned NoCopy volumes, a never-started inventory/input seeder, private stdin authorization and an isolated converter. Actual host PID/start/boot/pidfd and inherited cgroup v2 memory/swap/tasks/CPU limits must be verified before extraction. Default runsc is mandatory unless runc development is explicitly selected and opted in; unavailable runsc fails before allocation. The permit is a private trusted-host decision, not a cryptographic self-attestation. No source tar is unpacked by the host service and no workload gets a host path, daemon socket or secret.
- Converter exit, bounded report, request/inventory/manifest binding and fixed-file tar envelopes are checked before streaming a journaled immutable disk reference. Ready follows full storage verification, actual old PID/container-cgroup absence, container ID/name and both volume absence, and child archive collection. Stable reopen/collection preserve the same disk and never reset an intent. Failed acknowledged pre-input work has a narrow producer-fenced maintenance path; uncertain create/upload/start and complete crash reconciliation remain unaccepted.
- Final [Windows checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-prepare-validation-windows-final.json) pass format, strict workspace/all-target Clippy and 281 tests. Final [Linux checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-prepare-validation-linux-final.json) pass the same checks and 335 tests plus the actual optimized host build. Both bind 312 exact crate/Cargo/SQL/JSON/image inputs. Static musl converter construction uses the same frozen source and actual baked inventory.
- The [frozen actual local runc-development contract](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-prepare-actual-windows-frozen.json) passes nine groups, binds 315 inputs and confirms Complete collection. It independently reconstructs every chunk of a 67108864-byte ext4 disk, verifies whole SHA256 `6108c08c0e39a2a31529fd1df9bfb6315471a0f976a09c0a7491f452d1ade192`, runs read-only fsck, reads the exact pinned agent/init and guest workspace/identity, reopens after source-image deletion, refuses changed identity/builder/size/backend and anonymous volumes, and confirms idempotent disk collection/no relaunch. Its raw report SHA256 is `e0b7b4d786d7370fe50e77d3c3d3bf5b65f7ae0f217d1d0dced9578153523a51`. All fresh containers, volumes, images and temporary contexts are absent; unrelated Docker resources and useful caches are retained.
- Historical failures remain intact. The first real seeder refusal exposed Docker's omitted false `ReadOnly` representation; semantic normalization retains exact mount authority. The [early maintenance record](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-prepare-early-recovery-windows.json) confirms its original failed generation and resources were collected without replay. A later empty-output failure led to inspecting pinned Moby/Bollard stream handling: the parent's premature stdin shutdown could close its attached output; the parent now retains that half until actual exit and drainage. The [stable maintenance record](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-prepare-stable-recovery-windows.json) collects a Ready disk after a separate fixture inspection failure. Both maintenance records execute collection only; their default CLI runtime field does not mean runsc conversion was tested. The independent inspector now checks the fixed `/sbin/goldenhoop-init` location for its scratch fixture and records the failing target/size if a read differs. No failed report is rewritten as Passed/Complete.
- [Source-export CI45915409446](https://github.com/mark0-cn/GoldenHoop/actions/runs/45915409446) completes successfully on Windows and Linux at 0060b4e. The new `image-prepare.yml` gate builds the actual parent/converter and tests the default production runsc path on a disposable runner; that gate and actual boot of a produced disk remain required. This increment accepts neither production gVisor conversion nor complete M4. Native initialization/hard-manager recovery audits, disk/volume/memory snapshots and restore authority, templates, combined Stage, and all M5-M6 work remain active.

## M4 first production runsc result and bounded failure observations

- [Run45920852191](https://github.com/mark0-cn/GoldenHoop/actions/runs/45920852191) at 46845ed fails before conversion authorization, with zero accepted groups, no disk/manifest and Unknown collection. The [archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-prepare-45920852191-archive.json) verifies all 315 inputs against the immutable Actions head and preserves [raw Failed/Unknown evidence](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-prepare-45920852191-runsc.json), SHA256 `4ffb141ff9d411dfb43555043f016876f6350a08636a80f778c2434b31324714`. The host rejects the observed PID as not live; guest stderr and actual exit details were missing, so the underlying cause is unconfirmed. The fixture's original `source_commit` field is absent, explicitly recorded by the archive rather than invented. [Portable CI45920815193](https://github.com/mark0-cn/GoldenHoop/actions/runs/45920815193) passes both platforms and does not override the failed real gate.
- The parent now attempts bounded owner-checked container state, host process stat/cgroup and stdout/stderr capture before collection on failure. Log reads have a five-second bound, bounded raw outputs/digests/tails, and an encoded 16-KiB observation limit so escaped diagnostic content cannot overflow the durable job. Missing diagnostics remain unconfirmed. Existing error, dispatch fences, live-PID/cgroup/resource/permit checks and all success conditions are unchanged; no weaker runtime or fabricated completion is introduced.
- The actual fixture additionally records a trusted isolated kernel view with the converter's four capabilities/NNP/read-only/no-network settings and no host/input/output mounts or daemon access. It observes PID, virtual status, loopback, root mount and an actual refused root write. That diagnostic cannot accept the pipeline or substitute for host cgroup enforcement. A first local diagnostic wrapper exits on the expected EROFS because POSIX special-builtin redirection can terminate the shell; its [Failed/Complete record](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-prepare-failure-observation-actual-runc.json) remains intact. An external touch command now captures the same required refusal without aborting the wrapper. The [corrected actual local gate](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-prepare-failure-observation-actual-runc-current.json) passes all nine retained groups with 315 source bindings and Complete collection. All fresh local resources and image tags are absent.
- [Windows full checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-prepare-failure-observation-validation-windows.json) pass format, strict workspace/all-target Clippy and 281 tests; [Linux full checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-prepare-failure-observation-validation-linux.json) pass the same checks and 335 tests plus the actual optimized host build. Both bind 312 exact inputs. New runsc reports receive the complete Actions source SHA; the next real gate must supply the missing failure evidence. Production runsc/produced-disk KVM use, complete interrupted allocation/native recovery, snapshots/restore/templates, combined Stage and all M5-M6 work remain unaccepted.

Qualification: those two local reports bind the tested physical checkout, but
four unchanged files had CRLF bytes while the repository stores LF. Only 308/312
build bindings and 311/315 bindings in the linked local actual report directly
match 6085bda. The [explicit review](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-prepare-newline-binding-review.json)
retains both hashes and verifies that CRLF-to-LF conversion accounts for every
difference. The prepublish assertion failed, but its PowerShell sequence did not
stop the subsequent commit/publication; this was an agent execution error. No
historical result or fingerprint has been rewritten. The main checkout is now
canonical LF, and the combined checks below supersede that checkout qualification.
The publisher now requires explicit passed Windows/Linux reports and verifies
every required source input against immutable committed blobs before any GitHub
API access; its missing-report refusal has been tested.

The [second runsc gate](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-prepare-45924506330-archive.json) at
6085bda retains Failed/Unknown with all 315 inputs verified and its explicit
source SHA. It now captures exit1, no OOM, and ENOENT before authorization. The
separate trusted kernel view confirms PID1, NNP1, CapEff0x1b and actual EROFS,
but reports that `/sys/class/net` does not exist. The converter reads that path
during isolation verification, so the current incompatibility is identified.
The guarded network-interface enumeration must be repaired and actually tested;
no missing path is accepted as an empty network and no live/permit/resource
check is relaxed. [CI45924301352](https://github.com/mark0-cn/GoldenHoop/actions/runs/45924301352)
passes both platforms at 6085bda and cannot accept this failed runtime gate.

## M4 native metadata ownership boundary

- [Native root/metadata ownership](native-metadata.md) now refuses occupied roots with missing installation markers and ambiguous/foreign lock ownership. A typed installation/path claim is synced under the exclusive lock before no-replace marker publication; matching missing-marker recovery and valid legacy empty-lock migration preserve identity. No other installation can adopt the directory merely because its marker is absent.
- Atomic metadata cleanup retains the actual created descriptor. A create-new collision never deletes the pre-existing file, and a substituted device/inode is refused. Failed rename/no-replace attempts collect only their actual created temporary; file/parent sync and uncertainty semantics remain intact. Hard-crash pending-file reconciliation is not inferred from normal error cleanup.
- On the feature checkout based on 46845ed, [Windows full checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-metadata-validation-windows.json) pass 281 tests and [Linux full checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-metadata-validation-linux-first.json) pass 338, both with format, strict workspace/all-target Clippy and 312 exact input bindings. Three new tests execute actual filesystem/lock/refusal/identity boundaries; Linux Docker executes their root branch, while unprivileged callers test pre-allocation refusal. Static musl guest/rootfs construction is cache-only with no service container or image tag. These results do not claim a new KVM/SIGKILL recovery acceptance, full abandoned-writer collection, hard-manager recovery or complete M4-M6.
- The root/atomic change is now combined with bounded image diagnostics in the canonical main checkout. Fresh [Windows checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-metadata-canonical-validation-windows.json) pass 281 tests and [Linux checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-metadata-canonical-validation-linux.json) pass 338, both with full format/strict lint and 313 byte-exact inputs including both image Dockerfiles. The Linux gate also builds the actual optimized host service. The temporary build image is collected by its exact task owner. These new bindings supersede the four newline-only checkout differences above. Actual native KVM lifecycle verification of this ownership increment remains a separate required gate.

## M4 native ownership lifecycle verified; sysfs-independent converter check

- [Native run45926123930](https://github.com/mark0-cn/GoldenHoop/actions/runs/45926123930) at b3fa14d passes all 23 retained bootstrap/private/public KVM groups and Complete collection. Its [archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-45926123930-archive.json) verifies all 337 immutable source bindings and preserves raw SHA256 `12b226603c1ef61f7717c2bbd61553e4ab0e729b503b6b79e4475e7cb97fca35`. This verifies the existing lifecycle with the new root/atomic ownership boundary, including worker restart and expiry; it does not establish hard-manager death recovery, abandoned pending-file reconciliation or snapshots. [CI45925977551](https://github.com/mark0-cn/GoldenHoop/actions/runs/45925977551) also passes both platforms at the same commit.
- The second real runsc failure above identifies the absent `/sys/class/net` check after PID1/NNP/capabilities/read-only-root observations pass. Comparing gVisor's pinned RTM_GETLINK implementation and libc's interface-name API leads to `if_nameindex()`, requiring exactly loopback and rejecting observation failures, duplicates, invalid names and excessive counts. Enumeration includes unaddressed links; statistics output is diagnostic only. Missing sysfs never becomes a success condition and all other isolation, host-limit, live-process, authorization and success conditions remain intact. The [image-preparation documentation](image-preparation.md) links the applied upstream contracts.
- Fresh [Windows full checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-builder-interface-validation-windows.json) pass 281 tests and [Linux full checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-builder-interface-validation-linux.json) pass 339, with format/strict workspace-all-target Clippy and 313 exact build bindings each. The added Linux test compares libc names with all actual kernel links. The static musl converter and optimized host use the same frozen source. The [actual local runc-development contract](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-builder-interface-actual-runc.json) passes nine groups with 316 bindings and Complete collection, raw SHA256 `8d5c807409c5830f20b6181e40d5cc92ee535fbd9262d5e590c0ffa4276457ff`. All fresh owned containers, volumes, images and temporary contexts are absent; unrelated Docker resources and useful caches are retained.
- Actual runsc verification of this interface change is required next. Existing failed reports are unchanged. Produced-disk KVM placement, interrupted allocation and hard-manager/native recovery, disk/volume/memory snapshots, safe restore identities, templates, combined Stage and all M5-M6 work remain active; this increment does not accept complete M4 or weaken the full objective.

## M4 runsc authorization observed; exact syscall diagnosis and guest handoff gate

- [Run45927939744](https://github.com/mark0-cn/GoldenHoop/actions/runs/45927939744) at fb1bdf3 verifies 316 immutable source inputs in its [archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-prepare-45927939744-archive.json). It passes the revised interface/isolation checks and records actual host PID/cgroup limits before private authorization. Conversion then exits2 without OOM, reporting EINVAL, with no disk/manifest. Tools/staging and all provider/fixture resources are confirmed collected, so the result remains Failed/Complete. Raw SHA256 `11b520c2bc6b8abe35b381a59d157b45074f560865873756234618cadd91da19` is retained. The exact failing operation is unconfirmed; it is not attributed to an unobserved syscall. [CI45927905778](https://github.com/mark0-cn/GoldenHoop/actions/runs/45927905778) passes both platforms at fb1bdf3.
- Consulted the installed runsc release-20261123.1 source at 81f68cb7d4661a9313d891a1758a765abe8eb27e and official debugging/install documentation. The next independent gate captures selected file/process syscalls in an exact claimed root-owned directory. Bounded tails, whole hashes/lengths and source bindings are retained; logs are deleted only after the primary compute cleanup is confirmed. Missing/uncertain diagnostics remain unconfirmed. No runtime, resource, authorization, durability or success condition is relaxed.
- Added a separate actual default-runsc-produced-disk KVM gate. It verifies storage chunks/digest, fresh reopen after source-image deletion, an identical pinned boot disk, corrupt-digest refusal, actual jailed guest command/files and collection, and unchanged immutable inputs after guest writes. It does not substitute host extraction or a second mkfs for conversion. This new hardware gate remains unaccepted and will run after the converter failure is resolved.
- The [workload-base local conversion](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-prepared-guest-base-local-runc-current.json) passes nine groups, 316 exact bindings and Complete collection for a 268435456-byte disk, raw SHA256 `55ccab33fde38bc4d4cf7c7afb021400f60a18226892dcc7f8ad655cdf9504b1`. The earlier [fixture-only failure](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-prepared-guest-base-local-runc.json) retains Failed/Complete after BuildKit interpreted an image ID in FROM as a registry name; the fix verifies the owned local tag's exact ID and generated layer ancestry. All fresh containers, volumes, images and temporary contexts are absent. Rust/image build inputs are unchanged from the full Windows281/Linux339 checks; Python syntax is checked without creating caches. Production conversion, produced-disk KVM, all recovery/snapshot/restore/template/combined-stage and M5-M6 requirements remain active.

## M4 shared-volume publication compatibility correction

- [Run45930383149](https://github.com/mark0-cn/GoldenHoop/actions/runs/45930383149) at 4004da9 again fails conversion with EINVAL and no disk, while the primary report confirms Complete collection. Its [archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-prepare-45930383149-archive.json) verifies 316 primary inputs, raw SHA256 `ab075b1d9aad30c488185eab88d0609d69580b277e35007103b64166759cccaf`. The separate two-input diagnostic report remains Unknown: an unannotated collector assertion prevented retaining any syscall log. That implementation deficiency is recorded, and no old syscall/cleanup conclusion is invented. The current collector records bounded inventory, root/claim metadata and failure sites before strict deletion guards, preserving observations when collection refuses. An earlier [three-group Linux collector test](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-runsc-trace-collector-local.json) binds the old 4004da9 implementation and does not supersede its failed actual diagnostic gate.
- The [pinned upstream review](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-builder-shared-publication-upstream-review.json) identifies a necessary production incompatibility: gVisor defaults external mounts to shared mode, where its Gofer RenameAt explicitly rejects RENAME_NOREPLACE with EINVAL. The old converter always issued that operation. This is source-established applicability, not a reconstructed trace of an earlier failed invocation. tempfile3.27's no-clobber hard-link implementation supplies the alternative file-publication pattern; its ignored unlink failure is not adopted.
- The converter now claims a fresh generation directory with atomic mkdir, links synced data names without replacement, syncs data/parent, then links the complete manifest last. It validates descriptor-bound inode/length/link observations, syncs the committed directory and parent, requires actual staging removal and parent sync, and requires final single links. Directory presence/partial publication cannot establish Ready; zero converter exit, exact manifest/storage verification and actual compute/provider collection remain mandatory. No global filesystem-cache mode or weaker runtime is selected, and crash leftovers are not automatically adopted or replayed.
- Corrected [Windows full checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-builder-manifest-publication-validation-windows-current.json) pass 281 tests and [Linux full checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-builder-manifest-publication-validation-linux-current.json) pass 341, with format/strict workspace-all-target Clippy and 314 exact inputs each. Two new real filesystem groups cover content/inode preservation, required staging collection, existing-target refusal and foreign-link preservation. Root branches execute in Linux Docker; ordinary-user tests verify pre-allocation refusal. The initial [Linux unused-import failure](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-builder-manifest-publication-validation-linux.json) and the pre-correction Windows report remain historical evidence. The obsolete builder tag from that initial source was ownership-verified and collected before rebuilding.
- The [actual local runc-development contract](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-builder-manifest-publication-actual-runc.json) passes nine groups with 317 exact bindings and Complete collection, raw SHA256 `55c62604f37d2fb409f1e82b9198df83c788e4d27e21f1d41f2ec6e30f8112f8`. The [current Linux collector contract](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-runsc-trace-collector-local-current.json) passes five explicitly synthetic-input groups with two bindings and Complete fixture collection, raw SHA256 `8204f20c5865eb53e82123a25f3f292e4d037bb1065fe90587a5529f95ed424e`. All fresh task-owned local containers, volumes, images and temporary contexts are absent. These results accept neither real runsc nor KVM for the new protocol; those exact-source gates remain next. Full interrupted-allocation/native recovery, snapshots/restore/templates, combined Stage and M5-M6 scope remain intact.

## M4 actual default-runsc conversion and produced-disk KVM accepted

- At 0060f4b, [run45933834830](https://github.com/mark0-cn/GoldenHoop/actions/runs/45933834830) passes all seven primary image-conversion groups with Complete conversion-resource collection. Its [archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-prepare-45933834830-archive.json) verifies 317 inputs and raw SHA256 `aef87e20b0f3b6eac524f483a6814d8a60fd0fe16f18665241bbd2283b18bd4c`. The workflow conclusion remains Failed solely because auxiliary trace collection rejects legitimate `<unknown>` feature/delete command log names; that separate report retains Unknown and SHA256 `3f61938cb9d8311725f7638e9adad343369d41892665d726f6cbe7f5881fd83f`. The actual root/claim/file metadata are recorded, and no old cleanup result is rewritten.
- Independent [run45933943754](https://github.com/mark0-cn/GoldenHoop/actions/runs/45933943754) succeeds in all 14 prepared-disk KVM groups with Complete collection. Its [archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-prepared-guest-45933943754-archive.json) verifies all 321 inputs at the same immutable head and retains raw SHA256 `d7348cceb5c4457a467388d8f8e8587bc751f038c55ed0bf6def1f72d47da089`. Default runsc produces the exact 268435456-byte disk, SHA256 `413f3889e95de363ffe8d8dbe47ab384f30a0e5422e5d37f2478718595db5d4d`, after actual host authorization. The source is never executed and is removed before fresh Ready reopen; chunks, fsck, guest assets and identity are independently checked. A corrupt prepared-disk digest refuses before launch. Actual jailed KVM guest file/UID1000 command/isolation checks pass, VMM/jail/cgroup/fixture and conversion resources are collected, and guest writes leave the immutable inputs unchanged. This is private handoff evidence; no public image/snapshot/template capability is advertised.
- The diagnostic filename rule now accepts only the additionally observed `<unknown>` identity shape. A [six-group actual Linux replay](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-runsc-trace-collector-runtime-name-replay.json) uses synthetic log bytes with all real captured filenames, verifies bounded contents/digests and collection, and retains foreign/unfenced/nonprivate refusals. All three inputs, including the unchanged historical trace report, are byte-bound; raw SHA256 `6cf27ece49bd3817645e02856a4f9945c8d6be8ac5979a9e6047f59f0f653287`. The local fixture container/image are confirmed absent. This parser-only change leaves all 314 Rust/image inputs unchanged, so the passed Windows281/Linux341 checks and [CI45933647929](https://github.com/mark0-cn/GoldenHoop/actions/runs/45933647929) remain applicable. Complete real trace collection will be checked at combined Stage instead of delaying already passed components with another full conversion run.
- The [acceptance summary](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-prepared-guest-acceptance-summary.json) separates primary conversion, auxiliary diagnostics, independent hardware evidence and remaining scope. Interrupted provider/input/disk-write reconciliation, hard-manager/abandoned metadata recovery, production placement beyond this private handoff, disk/volume/memory snapshots, identity-safe restore, templates, combined M4 and all M5-M6 requirements remain active. The next freeze/restore work must separate the root agent from workload groups and fence/drain every workload start path; the existing PID1 proxy already runs outside their task group.

## M4 local image producer fences and same-generation crash recovery

- The [primary-source review](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-recovery-upstream-review.json) applies pinned Moby lifecycle locking, Linux file-description locks, actual Rust child kill/wait semantics and SQLite read-only WAL conditions. Local dispatch now requires a trusted root database and permanent kernel mutex inode. Pending recovery binds the original installation/database/lock/provider/boot, requires the prior PID/start identity to be gone in the same namespace and records each new producer before writes. It refuses remote storage settlement and copied database/lock authority.
- Private `reconcile-export` adopts a positively observed never-started carrier or resumes its exact immutable reference; absent unacknowledged creates stay Unknown without replay. Private `reconcile-image` resumes acknowledged output/disk/storage/provider/source collection checkpoints, verifies immutable content, and requires actual provider ID/name/PID/cgroup collection. It does not restart a converter or resend a permit. Original and last recovery errors remain separate from a confirmed outcome; stable consumer fencing remains the maintenance caller's responsibility. Early input/start/permit and native hard-manager recovery are still open.
- [Windows full checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-recovery-local-fence-validation-windows-current.json) pass 281 tests and [Linux-root full checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-recovery-local-fence-validation-linux-current.json) pass 345, each with 315 byte-exact inputs, formatting and strict workspace/all-target Clippy. Four new actual filesystem/process groups cover exclusivity and immutable inode/provider/database identity, hostile aliases/content, remote-fence refusal, actual SIGKILL, zombie visibility and reaping. The [initial Linux failure](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-recovery-local-fence-validation-linux-initial.json) remains unchanged: a forked unit fixture inherited another parallel test's open lock descriptor. The corrected independent-executable child is verified by the full rerun.
- The actual [source baseline](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-recovery-source-baseline.json) passes seven groups, [preparation baseline](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-recovery-prepare-baseline.json) passes nine and [runc-development crash suite](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-recovery-actual-runc-current.json) passes eight with Complete collection and 316/318/319 current source bindings. The crash report raw SHA256 is `c97c19e3dd1cae9f446fa9d8dcca185484eaf7d4d8af908fbcd8071d8da0ab1a`. Real delayed API effects, killed producers, partial source/disk writes and interrupted collection preserve the original generation/reference and already-published chunk inode/content. An independent observer rechecks every chunk and whole digest. The teardown excludes provider carriers, and request observations confirm no replayed create/start.
- The [acceptance summary](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-recovery-acceptance-summary.json) verifies every current source binding. Original read-only-observer failures retain Failed/Unknown; [separate maintenance](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-recovery-source-reader-maintenance-current.json) collects that exact retained fixture after the SQLite reader correction. The [independent collection report](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-recovery-owned-fixture-collection.json) verifies all six fresh fixture owners, contexts, containers, volumes/images and both owned build tags absent. Existing useful caches and unrelated Docker resources remain untouched. Predecessor helper reports are historical evidence rather than current-source acceptance.
- The new manual `image-recovery.yml` gate will verify actual default-runsc crash recovery after publication. This increment does not accept full M4 or advertise public image/snapshot/template capabilities. Host-boot/provider/database migration, remote writer settlement, earlier interrupted phases, native hard-manager/abandoned metadata recovery, production placement, snapshots/restore/templates, combined Stage and all M5-M6 requirements remain active.

## M4 actual default-runsc image recovery accepted

- [Run45943365621](https://github.com/mark0-cn/GoldenHoop/actions/runs/45943365621) succeeds at `03c54eb1fb1e3faa47706bd57abec56f6b63276f`. Its unchanged [raw report](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-recovery-45943365621-image-recovery-runsc-image-recovery-runsc.json) passes all eight groups with Complete collection. The [archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-recovery-45943365621-archive.json) verifies all 319 inputs against immutable commit blobs, raw SHA256 `fc9316de0508ecf8e4a3fae10eb16d2bd8ab017e51439c0c32e9c6b24fc1eef2`. Six actual producers/collectors receive SIGKILL. The source stays never-started; acknowledged default-runsc converter output resumes the same disk reference and published chunk inode/content without another converter start or permit. Real delayed original creates remain unconfirmed until positive observation. Independent chunk/whole readback and actual provider absence precede publication/collection; the workflow also confirms all exact owned build tags absent.
- [CI45943309261](https://github.com/mark0-cn/GoldenHoop/actions/runs/45943309261) succeeds on Windows and Ubuntu at the same implementation commit. The [updated acceptance summary](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-image-recovery-acceptance-summary.json) keeps local, actual default-runsc and historical helper-failure evidence separate. No production source or image build input changes for this evidence update, and passed KVM components do not wait on another full run solely to publish the new report. Combined M4, earlier uncertain phases, native hard-manager/abandoned metadata recovery, snapshots/restore/templates, production placement and the complete M5-M6 objectives remain active.

## M4 native manager recovery implementation; hardware acceptance pending

- The [pinned upstream review](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-manager-recovery-upstream-review.json) applies containerd's durable shim reconnect and independent runtime parenthood. The manager now holds its installation lease, verifies the prior process identity is actually absent and checks exact prior/persisted configuration before writes. It records socket/cgroup device-inode receipts, preserves replacements/unrecorded objects, and retains the previous epoch until a durable new publication. A fresh marker cannot overwrite an existing target; normal clients also verify those receipts and the actual root peer/epoch.
- Bounded independent observations reconnect acknowledged live running/paused supervisors. Their original VMM parenthood, console and absolute-expiry enforcement continue. Unconfirmed generations retain reservations; an existing unacknowledged create is never replayed. Every supervisor control call checks the pinned artifact, root PID/start and exact generation group. An adopted early supervisor without direct-child authority cannot be forcibly signalled before its original effect settles. Ready publishes control only; runtime capabilities still require an actual probe. Missing prior manager authority, changed configuration/boot or conflicting inventory refuses recovery.
- [Windows full checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-manager-recovery-validation-windows-fenced.json) pass 281 tests and [Linux-root checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-manager-recovery-validation-linux-fenced.json) pass 348, each with 316 verified current inputs, formatting and strict workspace/all-target Clippy. Real filesystem/socket replacement and kill/zombie/reap checks execute on Linux root. The bounded unacknowledged-reservation test exercises dispatch code without KVM and confirms no helper, provider path, journal change or runtime advertisement. The earlier successful 347-test check and subsequent test-module-placement lint failure remain unchanged as preliminary evidence. The final test module is at file end; no lint is relaxed.
- The [validation summary](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-manager-recovery-acceptance-summary.json) separates compile/kernel checks from the required hardware gate. [Preliminary](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-manager-recovery-preliminary-tag-collection.json) and [final](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-manager-recovery-local-tag-collection.json) check-image instances are ownership/identity-verified and collected, preserving useful caches and unrelated Docker resources. Python syntax is checked without creating caches.
- Added a separate actual KVM gate, `firecracker-manager-recovery.yml`, covering the retained bootstrap/private/public baseline plus manager SIGKILL command continuation, paused state, expiry with both worker/manager dead, live-owner exclusion, changed configuration and control-object preservation, explicitly injected supervisor-identity refusal, unrelated-generation probe and stale-epoch rejection. These runtime observations are not yet accepted. Earlier unacknowledged allocation/abandoned metadata, migration, prepared-image production placement, snapshots/restore/templates, combined M4 and the complete M5-M6 objective remain open.

## M4 manager recovery create-error and kernel-fixture correction

- The published implementation d54ac1b passes [Windows/Ubuntu CI45949903153](https://github.com/mark0-cn/GoldenHoop/actions/runs/45949903153). Its first [actual KVM gate45949925668](https://github.com/mark0-cn/GoldenHoop/actions/runs/45949925668) passes 21 retained baseline groups and three partial manager-refusal checks, then fails when the fixture renames a cgroup-v2 directory. The [source-verified archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-manager-recovery-45949925668-archive.json) retains Failed/Unknown and 342 exact inputs; no completed manager-reconnect acceptance is claimed. Raw SHA256 is `81d77c12d22b7d1ea12540603a66c6038fcab7095568f9a792ce1e4248a3c5a4`. Maintenance restart/manager collection was observed, but generation collection was not resampled afterward, so the historical Unknown remains.
- Upstream Linux v7.0 `cgroup_kf_syscall_ops` has no rename member; `kernfs_iop_rename` returns EPERM when no filesystem rename operation exists. The [updated primary-source review](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-manager-recovery-upstream-review.json) records both exact source hashes. The fixture now pins and verifies the recorded empty group, removes only that owned group, creates a genuinely different cgroup inode at its old path, requires rejection/preservation, and collects only its exact replacement. It never fabricates an old receipt. Failure cleanup restarts only an intentionally killed fixture manager before removing generations, then samples actual old PID/start and scoped-path absence.
- Source audit also found a separate direct-signal branch in create-error cleanup. It now calls the existing `remove_owned` path, applying the same adopted-supervisor and generation-group fences while retaining the request's original error. The expanded Linux test keeps a real sleep process absent from the engine child registry alive and its journal unchanged after an expired create retry; the fixture parent then kills/waits it and proves absence. This is an actual process/registry regression, not a KVM or actual-nonchild claim.
- Corrective [Windows checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-manager-recovery-validation-windows-signal-fenced.json) pass 281 tests; [Linux-root checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-manager-recovery-validation-linux-signal-fenced.json) pass 348, with format/strict all-target workspace lint and 316 exact inputs each. The [owned check image](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-manager-recovery-signal-tag-collection.json) is identity-verified and absent. Current Python fixture syntax passes without generated caches. Corrected actual KVM acceptance remains required; full remaining M0-M6 scope is unchanged.

## M4 actual same-boot manager crash recovery accepted

- At ef8c360, [KVM run45951829900](https://github.com/mark0-cn/GoldenHoop/actions/runs/45951829900) passes all 32 bootstrap/private/public groups, including 17 public groups, with Complete collection. The [archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-manager-recovery-45951829900-archive.json) verifies all 342 source inputs against the immutable head and preserves raw SHA256 `0ba600dbaf4c48090a67920161d7ebe10488675029b48ea4c93940a891cdbfd7`. [Windows/Ubuntu CI45951776933](https://github.com/mark0-cn/GoldenHoop/actions/runs/45951776933) also passes at that exact source.
- Three actual manager SIGKILLs are followed by parent wait and original PID absence. A running public command retains its guest PID, VMM, nonchild supervisor and execution ID, and writes its once-file exactly once. Actual live-owner, changed-configuration, replacement socket/cgroup-inode and stale-epoch refusals preserve scoped objects. An explicitly injected supervisor start-tick mismatch remains unconfirmed while a different real generation still probes successfully; this is not claimed actual PID reuse. A second crash preserves an actually paused VM until explicit resume.
- An actually paused VM expires with worker and manager dead; final independent samples observe both original process identities and all scoped jail/VM/supervisor groups absent. Six retained generation records are positively resampled after final collection. The manager, source fixture, export carrier and run-owned rootfs image are collected; the successful workflow includes its final owned-tag absence gate. Earlier Failed/Unknown is retained unchanged in the [acceptance summary](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-manager-recovery-acceptance-summary.json).
- This accepts the tested same-boot/exact-configuration manager scope only. Earlier uncertain allocations/abandoned metadata, public prepared-image placement, disk/volume/memory snapshots, safe restore, templates, combined M4 and all M5-M6 remain active. The [next snapshot/restore implementation contract](native-snapshots.md) applies pinned Firecracker constraints and lists actual gates; it is explicitly planned, not implemented support. No Rust/build input changes are needed for this evidence/documentation publication.

## M4 inode-bound interrupted metadata implementation

- The [upstream review](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-metadata-recovery-upstream-review.json) applies atomic-write-file's documented named commit window, Linux unnamed files/xattrs/descriptor locks and SQLite's complete-journal/exclusion requirements. Rust now attaches a bounded receipt to the actual unnamed inode before publishing its pending name. It binds parent/target/mutex, process/start/boot/namespace/executable, new content/inode, and the prior target's inode/hash/ctime/receipt digest. Per-target permanent coordination inodes are useful store state and do not globally serialize unrelated generation writes.
- New installation locks publish complete identities. Initial claim recovery checks exact installation/root bytes, and marker recovery follows validation and acquisition of that durable claim. Manager/config recovery checks the exact configured shape; canonical generation/artifact recovery retains independently unconfirmed entries. Private bootstrap and persistent journals share the same descriptor-relative primitive. Completion of metadata publication never reissues a runtime create, signals a reused PID or establishes a live runtime capability.
- [Seven targeted actual Linux-root checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-metadata-recovery-native-initial.json) pass. They exercise six real initial/replacement SIGKILL cuts, same-inode recovery, a live locked producer with a different target still writable, copied/changed target/pending/mutex/parent/content/link refusals, interrupted installation-lock/marker recovery and final scoped fixture absence. [Windows full checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-metadata-recovery-validation-windows-fenced.json) pass 281 tests and [Linux-root full checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-metadata-recovery-validation-linux-fenced.json) pass 351, including format and strict all-target Clippy, each with 318 exact source/build inputs. The initial unused-import lint failure and subsequent nonprivate-test-directory failures remain historical; the import was removed and test directories explicitly set to 0700 without relaxing production checks.
- [Fixture collection](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-metadata-recovery-local-collection.json) verifies both successful check-image identities and absence, and confirms the earlier failed-check tag is absent. Useful caches and unrelated Docker resources remain. The [acceptance summary](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-metadata-recovery-acceptance-summary.json) retains the required next real-backend gate separately.
- Added `firecracker-metadata-recovery.yml`: retain all 32 actual KVM groups and add five actual release-manager `renameat2` cuts using bounded strace delays, no fabricated syscall returns, root PID/start/executable observations and pidfd SIGKILL. Normal production startup must recover the lock/marker/config/control receipts, rotate the manager where appropriate and confirm exact control collection. These 37 runtime groups remain unverified until the published candidate passes. Earlier cgroup/jail/supervisor/VMM allocation effects without acknowledged receipts, prepared-image production placement, snapshots/restore/templates, combined M4 and all M5-M6 remain active.

## M4 metadata release gate: paused projection fixture correction

- [Run45959448588](https://github.com/mark0-cn/GoldenHoop/actions/runs/45959448588) at 3602f2d passes 21 retained groups and seven partial manager checks, then fails public resume after a second actual manager crash. The original VMM/supervisor remain alive, and the replacement manager authenticates the actual Paused generation. The public API returns InvalidState; its exact projected state at rejection was not captured. Expiry is still over three minutes away. The [archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-metadata-recovery-45959448588-archive.json) verifies all 346 inputs and retains Failed/Unknown, raw SHA256 `405ec8f5a5c369ce03cd5933a32deb8136f8ae3e42494251ca6678437237b2ae`. New syscall-cut cases had not run. [CI45959317863](https://github.com/mark0-cn/GoldenHoop/actions/runs/45959317863) passes Windows and Ubuntu.
- Source review confirms that the public store refuses Unknown/non-live states while the worker repairs its projection independently of native listener readiness. The fixture now records bounded public state transitions and requires actual public Paused with desired Paused before issuing a single resume request, retaining native paused/identity checks. The failed report supports a projection-race diagnosis indirectly; no unseen public state is asserted as fact.
- Failure cleanup now records the native JSON reply and retains individual attempt errors. After normal production manager drainage it independently resamples each original PID/start and scoped path; only actual absence permits Complete collection. Unparsed/unowned inventory and unconfirmed final observations remain Unknown. This does not rewrite the earlier Failed/Unknown report or convert the test failure into success.
- The gate now runs five real release-metadata cuts before the retained driver/public baseline. All 37 groups are still required. Completed Rust dependencies may be cached when runtime acceptance fails; actual build/source and hardware gates remain. Python syntax passes and all 318 Rust/build inputs still match the existing Windows281/Linux-root351 full checks, so this fixture-only correction does not require another local full compile. Corrected actual release/KVM acceptance remains pending; complete M4-M6 is unchanged.

## M4 metadata release gate: observer shutdown correction

- [Run45962924840](https://github.com/mark0-cn/GoldenHoop/actions/runs/45962924840) at ccc5a5a completes six bootstrap groups and reaches the first actual installation-lock pending inode with a complete receipt. The fixture sends authenticated pidfd SIGKILL, then times out waiting 15 seconds for strace with a 30-second injection delay. Its failure path stops the owned observer, confirms original writer absence and completes production manager recovery/drainage. The [archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-metadata-recovery-45962924840-archive.json) verifies all 346 inputs and retains Failed/Complete, raw SHA256 `e47494adc3e1c0125034f799b6238a04ec7a2a0180015c9f5534035841fcff87`. Recovery during cleanup does not count as a completed positive syscall case. [CI45962628513](https://github.com/mark0-cn/GoldenHoop/actions/runs/45962628513) passes Windows and Ubuntu.
- The [strace manual](https://man7.org/linux/man-pages/man1/strace.1.html) and [Linux ptrace contract](https://man7.org/linux/man-pages/man2/ptrace.2.html) define --kill-on-exit/PTRACE_O_EXITKILL. [strace v6.19 delay.c](https://github.com/strace/strace/blob/v6.19/src/delay.c) maintains an injection timer independently. After sending writer SIGKILL, the fixture now stops its exact owned observer immediately and waits for original PID/start identity absence before restarting production. It still requires the same pending inode, normal recovery, control drainage and all 37 groups; no syscall return is fabricated or runtime guard relaxed. Only Python/docs/evidence change, and all 318 Rust/build inputs retain their passing full-check bindings. Actual release/KVM acceptance and complete M4-M6 remain pending.

## M4 actual inode-bound interrupted metadata recovery accepted

- At d45128f, [run45965632592](https://github.com/mark0-cn/GoldenHoop/actions/runs/45965632592) passes all 37 actual groups with Complete collection. The [archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-metadata-recovery-45965632592-archive.json) verifies 346 inputs against that immutable head and retains raw SHA256 `43fdf474cf90965fe5f21be0052565e47a02578fb7f6867cfcf8090aa020d949`. [Windows/Ubuntu CI45965574676](https://github.com/mark0-cn/GoldenHoop/actions/runs/45965574676) also passes at the same source. The passing Windows281/Linux-root351 full reports remain bound to the identical 318 Rust/build inputs.
- All five actual release-manager cuts pass: initial installation lock, installation marker, root configuration, and manager control receipts before/after socket readiness. Each authenticates the writer PID/start/executable, sends pidfd SIGKILL, reaps the owned observer and positively observes original writer absence. Lock/marker recovery retains the actual pending inode; config/control recovery reports the completed target. Production startup and normal drainage complete in every case.
- The retained 32 actual bootstrap/private/public groups, including 17 public groups, also pass. Owned fixture, control, runtime, export carrier and run image collection are confirmed in the raw report. Both earlier failed reports remain unchanged. This accepts same-boot, exact-context SIGKILL recovery for these metadata publications; earlier unacknowledged allocation effects, host power loss/migration, prepared-image production placement, snapshots/restore/templates, complete M4 and all M5-M6 remain open.

## M4 acknowledged generation cgroup implementation

- The [upstream review](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-cgroup-receipts-upstream-review.json) applies pinned OpenContainers cgroup-v2 descriptor resolution and Linux whole-tree kill semantics. Supervisor and VM journals now acknowledge actual cgroup device/inode before budgets, membership or launch. Same-boot recovery refuses existing unrecorded/replaced objects. Missing receipts default to absent for legacy decoding without granting collection authority.
- All control files open relative to the verified group descriptor through constrained openat2 on actual cgroup v2; no pathname fallback is used. VM collection verifies the group before direct PID signals. Machine Drop uses the same object fence. Supervisor collection only removes its acknowledged empty group. [Native cgroup documentation](native-cgroups.md) states the supported and remaining boundaries.
- [Windows full checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-cgroup-receipts-validation-windows-initial.json) pass 281 tests and [Linux-root full checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-cgroup-receipts-validation-linux-initial.json) pass 353, including formatting and strict all-target Clippy, with 320 exact inputs each. Two new ordinary Linux tests exercise actual descriptor resolution/link/escape refusal and ordinary-directory refusal. The explicitly ignored root/writable-cgroup test is compiled but excluded from those counts. [Owned check-image collection](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-cgroup-receipts-local-collection.json) verifies exact image identity/labels and tag absence; useful caches and unrelated Docker resources remain.
- Added firecracker-cgroup-receipts.yml: compile the exact ignored release test with frozen source/binary bindings, require four actual owned-cgroup refusal/kill/reap/replacement/Drop groups, independently confirm final group/PID-start absence, and retain all 37 accepted metadata/KVM groups. This 41-group gate remains required before hardware acceptance. Earlier VM-root/unacknowledged allocation effects, public image placement, snapshots/restore/templates, combined M4 and all M5-M6 remain active.

## M4 cgroup release gate: Cargo artifact discovery correction

- [Run45968932022](https://github.com/mark0-cn/GoldenHoop/actions/runs/45968932022) at e247c53 stops after successful Rust test compilation: the Python helper rejects the executable at its hardcoded target/release/deps check. No cgroup/KVM scene runs and no runtime JSON is produced; auxiliary upload fails as well. The [terminal archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-cgroup-receipts-45968932022-archive.json) retains zero records, and the [original failed build log](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-cgroup-receipts-45968932022-failed-build.log) retains the actual assertion. The old exact executable path was not recorded. This is Failed/NotExecuted, not a runtime or collection pass.
- Cargo official artifact/metadata schemas expose the actual executable, package, manifest, target source, test profile and configured directories; its documented private build layout changed in 1.100. The helper now validates these supported bindings inside the workspace target, retains source/binary hashes and records the observed executable. A separate build-only JSON is emitted on success/failure, explicitly without a runtime or cleanup result. All 320 Rust/build inputs still match passing Windows281/Linux-root353 full checks; Python syntax passes. The same four actual cgroup groups and 37 retained metadata/KVM groups remain required. Complete M4-M6 scope is unchanged.
- A [real cached Windows Cargo 1.99.1 observation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-cgroup-receipts-cargo-artifact-observation-windows.json) confirms exact package/manifest/lib-source/test-profile/filename/configured-target bindings and source stability using the existing compiler cache. It records the older debug/deps layout; it executes no tests and does not claim release, Cargo 1.100 or actual cgroup acceptance. The new dedicated gate must verify those remaining conditions.

## M4 actual generation cgroup receipt fencing accepted

- At75bda2b, [run45971316239](https://github.com/mark0-cn/GoldenHoop/actions/runs/45971316239) passes all 41 actual groups with Complete collection. The [archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-cgroup-receipts-45971316239-archive.json) verifies 350 runtime inputs and preserves raw SHA256 `83b9e504c7c126abab5299a62fed8c04281912c661bd30fed7bb76ba4722b893`. [Windows/Ubuntu CI45971263104](https://github.com/mark0-cn/GoldenHoop/actions/runs/45971263104) also passes at the same source. Passing Windows281/Linux-root353 full reports bind the identical 320 Rust/build inputs.
- Four actual root/writable-cgroup groups pass: missing/changed/old-boot receipt refusal leaves the original child alive; authorized cgroup.kill is followed by parent wait and group removal; a same-name replacement has a different actual inode, with stale open/read/kill/removal refused; actual Machine Drop preserves its new process and membership. The fixture then normally kills/reaps its own child and collects its acknowledged replacement. Python independently confirms exact group and original PID/start absence. These observations use actual cgroups, not an ordinary-directory stand-in.
- The retained 37 metadata/KVM groups, including five actual release-manager cuts and 17 public groups, also pass. Owned fixture/control/runtime/export/image collection is confirmed; the final workflow also confirms exact image and temporary build-manifest absence. The separate successful Cargo build-only report verifies 320 inputs and records no runtime result; the actual ignored test binary binds 318 compiled Cargo/crate inputs. Its observed executable lives under target/release/build/.../out, confirming why a private deps assumption is inappropriate. Build evidence is not counted as a runtime group.
- The first Failed/NotExecuted build log and archive remain unchanged. VM-root inode receipts, marker/partial-deletion recovery, earlier irreducible allocation effects, public image placement, snapshots/restore/templates, combined M4 and all M5-M6 remain active. No production capability beyond the tested native contract is advertised.

## M4 acknowledged VM-root recovery implementation

- The [source review](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-root-recovery-upstream-review.json) applies Rust/cap-std descriptor traversal and Linux resolution requirements. New roots attach a complete bounded xattr with generation/path/parent/root device+inode, kernel birth time, nonce, creating PID/start/boot/executable and PID namespace. Their journals acknowledge it before marker/descendant/artifact effects. Unsupported creation evidence/xattrs/local filesystems refuse. Existing unrecorded/copied/replaced roots are preserved, rather than claimed by filename or marker text.
- Collection durably records intent before destructive effects and retains original VMM identities. A new collector must fence the original writer, including actual parent reaping, and resample runtime absence; PID files alone grant no adopted VMM authority. Verified handles constrain descendant opens and relative unlinks, reject mount crossings, and prove original inode unlink plus no-follow path absence. Marker removal may happen first; acknowledged prelaunch and partially deleted roots can resume collection without replaying create. Drop uses both root and cgroup fences. [Native root documentation](native-roots.md) states these boundaries.
- [Windows full checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-root-recovery-validation-windows-initial.json) pass 281 tests; [Linux-root full checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-root-recovery-validation-linux-initial.json) pass 357, including formatting and strict all-target Clippy, with 323 frozen inputs each. [Earlier targeted checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-root-recovery-filesystem-corrected.json) pass six actual root filesystem/process cases: two real SIGKILL windows, live/zombie refusal, same-inode recovery, copied/birth/context/link refusal and final fixture absence. That report predates final mount/local-store guard additions and is not current-source acceptance. The initial fixture multiplication compile error remains historical. [Local collection](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-root-recovery-local-collection.json) verifies both exact successful check-image identities/labels and absence, plus absence of the failed tag; useful caches and unrelated Docker resources remain.
- Added the 47-group firecracker-root-recovery.yml gate: require two actual bind-mount groups from the explicitly ignored source-fenced Rust test, four actual release root supervisor/manager cut/refusal groups, and all 41 retained cgroup/metadata/KVM groups. The release fixture checks physical objects and PID/start/executable context before pidfd SIGKILL, retains interrupted-request results, and separates production pre-ack refusal from separately observed empty-fixture rollback. No runtime success is inferred from EOF. This actual gate is pending; public image placement, snapshots/restore/templates, combined M4 and all M5-M6 remain active.

## M4 actual acknowledged VM-root recovery accepted

- At2038512, [run45980384093](https://github.com/mark0-cn/GoldenHoop/actions/runs/45980384093) passes all 47 actual groups with Complete collection. The [archive](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-root-recovery-45980384093-archive.json) verifies 355 runtime inputs against that immutable source and retains raw SHA256 `b6096c7e30fcc803c743a353a8f663c82c9d1f7e942381e67f04ccd0143772d3`. [Windows/Ubuntu CI45980262655](https://github.com/mark0-cn/GoldenHoop/actions/runs/45980262655) also passes there; the full Windows281/Linux-root357 reports bind the unchanged 323 Rust/build inputs.
- The actual mount test refuses a real bind mount while preserving its source sentinel, then removes the same original root after verified unmount; independent observation confirms fixture/mount absence. The actual release pre-ack cut leaves a real unrecorded root, refuses remove and same-intent create, keeps its capacity reservation, admits an independent VM and refuses a third request. The observer separately removes only its witnessed still-empty fixture object after producer absence; this is not production auto-adoption or a cleanup pass for the refused operation.
- Actual pending-journal recovery retains the original pending journal inode and root inode, then collects through the normal release manager without replaying create. Actual partial deletion recovers after marker unlink with the original VMM identity still recorded. A separate actual copied-marker/xattr replacement is refused with both directories preserved; restoring the original permits normal collection. Every cut authenticates the actual source processes, uses pidfd SIGKILL and confirms original writer/manager absence before restart. All four release cases finish with scoped generation/control collection.
- All 41 retained groups also pass. The separate successful build-only report verifies 325 inputs and makes no runtime claim; the ignored test binary binds 321 compiled Cargo/crate inputs. The final workflow confirms exact image and temporary build-manifest absence. Host power loss/migration, earlier irreducible ownership gaps, public prepared-image placement, snapshots/restore/templates, combined M4 and all M5-M6 remain active.

## Prepared-origin development cuts

The third prepared-origin [actual run46183965752](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-prepared-46183965752-archive.json)
passes13 of15 groups: parent-content GC, recapture, the72-task independent
replacement and all three physical content collections now succeed. Recovery
checking then queues a new normal command behind a still-running source counter,
consistent with the agent's documented one-slot command execution and the SDK
wait deadline. The [source-backed diagnosis and Jupyter comparison](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-prepared-source-recovery-diagnosis.json)
retain that inference boundary. The corrected fixture checks original source
execution identity/start time, counter progress and file RPCs across restart;
independent targets still execute fresh UID/network/environment probes. Partial
recovery observations are retained before each check. No timeout or Rust guard
changes. All eight native generations, four target references, four disks and
provider/fixture objects are positively collected. [CI46183924859](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-prepared-collection-ci-46183924859.json)
passes888 Rust/72 SDK checks on the unchanged425 inputs. The new
[preflight](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-prepared-source-recovery-preflight.json) passes
its stated fixture-only checks; a new15-group actual gate remains required.
Full M4-M6 remains incomplete.

The second prepared-origin [actual run46182458503](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-prepared-46182458503-archive.json)
passes11 of15 total groups, including two captures after original image GC,
correct cross-image rejection and two independent targets with48/64 task limits.
It then fails because the fixture reads physical `disk_absent` from the metadata
inspection response. The [diagnosis](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-prepared-collection-diagnosis.json)
binds the actual traceback, authoritative Rust response shapes and a pinned
containerd synchronous-GC comparison. The fixture now calls idempotent native
collection after public deletion and retains all physical-absence assertions.
Seven native generations and all run-owned objects are positively collected;
that cleanup does not turn the failed acceptance gate into a pass.
[CI46182303059](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-prepared-rejection-ci-46182303059.json) passes888
Rust/72 SDK checks on the unchanged425 runtime inputs. The new
[preflight](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-prepared-collection-preflight.json) passes only its
stated syntax/import/CLI checks. Recapture, content-GC independence, recovery and
the full15-group actual gate remain required. Full M4-M6 remains incomplete.

The first prepared-origin [actual run46180192465](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-prepared-46180192465-archive.json)
fails a fixture error-code assertion after two real source VMs, original-image
job/chunk GC and two Ready isolated rootfs captures succeed. The crossed-image
restore correctly returns HTTP409/conflict; the test expected invalid_request.
[Diagnosis](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-prepared-rejection-diagnosis.json) binds the exact
Rust contract and pinned OpenSandbox restore-configuration comparison. The
correction requires exactly409/conflict and retains record/reference no-allocation
checks. All five native generations, three disk objects, the one probe target
reference and provider/fixture objects are positively collected. Independent
prepared boot/recapture/recovery remain unverified.
[Full CI46180110060](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-prepared-ci-46180110060.json) passes888 Rust/72
SDK checks with425 byte-verified runtime inputs. Those inputs remain unchanged.
The [corrected preflight](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-prepared-rejection-preflight.json)
establishes syntax/imports/SDK/CLI wiring only; the corrected15-group actual gate
still needs its own run. Full M4-M6 remains incomplete.

The prepared-origin runtime source d7c43ee now passes
[full CI46178574773](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-origin-ci-46178574773.json):888 Rust/72 SDK
aggregate passes across both jobs, with425 byte-verified inputs. A new targeted
prepared-rootfs workflow uses the actual runsc converter and inspector, two
prepared sources, original-image chunk GC, changed-resource independent boots,
recapture after parent content GC, and manager/worker SIGKILL at four-VM capacity.
It requires15 actual groups and positive native/provider/content/reference
collection. [Preflight](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-prepared-fixture-preflight.json) passes
syntax/imports, SDK method and fixed-config consistency, and CLI/dependency wiring
only. Actual prepared-origin KVM acceptance remains pending; the baseline public
rootfs acceptance and full M4-M6 scope are unchanged.

The independent origin candidate distinguishes original configured/prepared
image identity from the current writable or restored disk. Capturing a rootfs
target preserves the admitted original origin; configured memory-restored
sources retain the configured image identity. Prepared sources validate the
immutable prepared manifest against the administrator's builder inventory and
use the exact format1 guest-config bytes installed by the builder. Disk-only
restore validates that original image name and its origin-specific protected
boot contract without reopening a mutable preparation job or original content.
Three new local regressions cover prepared public projection and fresh resource
requests, recapture of independent configured/prepared targets without original
content, and refusal of transposed prepared metadata.
[Initial Linux validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-origin-linux-initial.json) passes
compilation and strict workspace/all-target clippy, then identifies two fixture
mismatches: an overlong synthetic Unix socket root and an old boot fixture using
the captured digest as its configured base. Both fixtures are corrected while
retaining the production checks; the old boot case additionally asserts refusal
of that crossed origin. [Focused Linux validation](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-origin-linux-diagnostic.json)
passes format, strict workspace/all-target clippy and all9 affected/new cases.
Its exact image is positively [collected](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-origin-diagnostic-image-collection.json).
The [frozen Windows check](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-origin-windows.json) passes format,
strict workspace/all-target clippy,351 Rust and36 SDK tests on the same425 inputs.
The [frozen Linux check](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-origin-linux-frozen.json) passes
format, strict workspace/all-target clippy and515 Rust tests on those same425
inputs. Its exact test image is positively
[collected](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-rootfs-origin-image-collection.json). Actual prepared-origin
KVM acceptance remains pending. The inherited public finalization correction is
accepted on [main](https://github.com/mark0-cn/GoldenHoop/commit/e0a138bb17aa06a93c0f3381484d406c2858b665)
with885 Rust/72 SDK CI passes and14 actual groups. Full M4-M6 remains incomplete.
