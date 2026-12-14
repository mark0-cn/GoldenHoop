# Runtime capabilities and tested platforms

[简体中文](runtime-capabilities.zh-CN.md)

Start with [runtime selection](choose-runtime.md) if you need to decide
what to install. This reference describes the tested Linux x86-64
configurations. Check the actual [profile API](control.md#rest-surface)
for an installation's availability and enabled features. A failed,
skipped, or unexecuted probe leaves the profile or feature unavailable or
unverified. The workload does not move to another runtime.

| Profile | Tested platform and required configuration | Runtime evidence |
| --- | --- | --- |
| `local-runc-dev` | Linux x86-64, Docker Engine, runc development profile selected explicitly; compatible cgroup and namespace configuration | [Local runtime, credentials, policy and storage gate](https://github.com/mark0-cn/GoldenHoop/blob/dd52799debc599c98d040f22080080a898cf4158/docs/evidence/m3-native-45839996451-archive.json) |
| `local-gvisor` | Linux x86-64, Docker Engine with `runsc`; the installed Ubuntu 24.04 fixture used Docker 28.0.4 and runsc `release-20261123.2` | [Local gate](https://github.com/mark0-cn/GoldenHoop/blob/dd52799debc599c98d040f22080080a898cf4158/docs/evidence/m3-native-45839996451-archive.json), [installed service receipt](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m6-installed-gvisor-46633913057.json) |
| `local-firecracker` | Linux x86-64 with KVM, configured jailer, cgroup v2 and pinned guest build; the fixture uses Firecracker 1.18.0 and guest Linux 6.18.62. Use systemd 254 or newer for the installed native namespace. | [KVM stage](https://github.com/mark0-cn/GoldenHoop/blob/dd52799debc599c98d040f22080080a898cf4158/docs/evidence/m4-stage-46451195398-report.json), [installed supervisor upgrade](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m6-kvm-upgrade-46670765393-verified.json), [setup](firecracker-installation.md) |
| `kubernetes-gvisor` | [Scoped Kubernetes installation](kubernetes-installation.md), approved gVisor RuntimeClass and guarded agent, verified CNI and PostgreSQL; the package fixture uses the pinned runsc `release-20261123.2` with disconnected networking. | [M5 stage](../tests/fixtures/milestone-receipts/m5-stage-46636319506-verified.json), [packaged lifecycle and CSI receipts](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m6-packaged-kube-46659753176-runtime-verified.json) |
| `kubernetes-kata` | Scoped Kubernetes with PostgreSQL, Kata 4.4.0, KVM/QEMU, pinned `kata-qemu-runtime-rs` identity, and the [detached CNI with approved guard](kubernetes-reservation.md) | [M5 stage](../tests/fixtures/milestone-receipts/m5-stage-46636319506-verified.json), [real packaged Kata receipt](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m6-packaged-kube-46659753176-runtime-verified.json) |
| `kubernetes-firecracker` | Scoped Kubernetes with PostgreSQL, trusted node identity and journal, a registered KVM node pool and pinned Firecracker, jailer and guest assets. | [M5 stage](../tests/fixtures/milestone-receipts/m5-stage-46636319506-verified.json), [actual packaged node worker receipt](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m6-packaged-kube-46659753176-runtime-verified.json), [node setup](kubernetes-firecracker.md) |

**Base** means available after the runtime's normal availability probes.
**Opt** means separately configured and verified. **—** means the
capability is not offered for that profile. An unverified installation
must not interpret either Base or Opt as a successful live probe.

| Public capability | Docker local (runc dev and gVisor) | Local Firecracker | Kubernetes gVisor | Kubernetes Kata | Kubernetes Firecracker | Conditions and evidence |
| --- | --- | --- | --- | --- | --- | --- |
| `Commands` | Base | Base | Base | Base | Base | Original guest command result and collection under the profile's gate above. |
| `Files` | Base | Base | Base | Base | Base | Authenticated file I/O uses the workspace allowed by the profile. |
| `ShellSessions` | Opt | — | — | — | — | [Session probe and durable interaction](sessions.md). |
| `Pty` | Opt | — | — | — | — | Separately observed terminal support and [actual resize/input/recovery](sessions.md). |
| `CodeContexts` | Opt | — | — | — | — | Cached trusted image and [one successful stateful probe per configured language](code-languages.md); Python, Java, Go, TypeScript, Bash and JavaScript. |
| `IsolatedSessions` | Opt | — | — | — | — | Actual nested container probe, reserved resources and [immutable inherited feature limits](isolated-sessions.md). |
| `Pause` | Base | Base | — | — | — | [Local container lifecycle](docker.md) and [KVM jailer and original VM checks](development/verification.md#retained-acceptance-by-milestone). |
| `RootfsSnapshot` | — | Opt | — | — | — | Pinned inspector and [configured or prepared origin capture and independent restore](development/storage.md#snapshots-and-independent-disks). |
| `ManagedVolumes` | — | Opt | Opt | — | — | [Native ext4 store](managed-volumes.md) or [approved CSI claim and actual reclaim probe](kubernetes-managed-volumes.md). Require original lease or claimant collection. |
| `VolumeSnapshot` | — | Opt | — | — | — | Separate native snapshot store, settled original attachment and [actual capture, deletion and restore](development/verification.md#retained-acceptance-by-milestone). CSI attachment evidence does not include snapshots. |
| `MemorySnapshot` | — | Opt | — | — | — | [Configured actual RAM continuation probe](development/firecracker.md#memory-restoration-and-collection), compatible kernel and host, and pinned inputs. |
| `NetworkIsolation` | Base | Base | Base | Base | Base | Configured namespace and protocol restrictions: local default isolation, no NIC for native KVM, and verified scoped Kubernetes profile boundaries. See the profile gates above. |
| `NetworkPolicy` | Opt | — | — | — | — | [Live application, recovery and cleanup](network-policy.md) with administrator configuration; Kubernetes uses the scoped default-deny deployment policy. |
| `SecretInjection` | Opt | — | — | — | — | Private vault and [actual ordinary-UID HTTP/TLS receiver probe](credentials.md#configure-the-worker). |
| `Gpu` | — | — | — | — | — | The published alpha offers no GPU profile. The candidate [gVisor NVIDIA path](kubernetes-gpu.md) requires a live hardware acceptance check; positive hardware evidence remains unverified. |
| `Artifacts` | Opt | Opt | Opt | Opt | Opt | Configured storage must pass its probe. The [storage contract](artifacts.md) covers retained content and deletion. The cluster profile gates include PostgreSQL and an approved S3-compatible backend. |
| `Diagnostics` | Opt | — | — | — | — | [Actual host CPU, memory and process identity observation](diagnostics.md) for the Docker profile. |
| `TemplateStartup` | — | Opt | — | — | — | [Native independent boot or continuation probe](development/storage.md#template-publication-and-startup), with original inputs and confirmed collection. |
| `WarmPool` | Base | Opt | Base | — | — | [Fresh boot and one-time claim](sandbox-pools.md). Local Firecracker requires the verified desktop image and memory snapshots. [Accepted gVisor cluster pool](development/verification.md#retained-acceptance-by-milestone), including original reservation recovery and independent cleanup; resource and placement limits still apply. |

The accepted cluster stage also includes bounded batches on the gVisor
profile, independent TTL expiry and PostgreSQL worker recovery. Windows
and macOS are development and client environments; this release gate does
not verify native sandbox execution on them. Other hardware, versions and
deployment combinations without passing reports remain unverified.
