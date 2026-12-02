# Reference coverage and remaining acceptance

The [public snapshot interface](public-snapshot-api.md) and
[restoration bridge](public-snapshot-restoration.md) implement source-authorized
capture/read/list/delete and independent targets with retained task bindings.
[Configured memory](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-public-memory-acceptance-summary.json),
[configured/prepared rootfs](rootfs-public.md), and
[public startup/RAM continuation](template-startup.md) have separate actual KVM
acceptance. The startup gate passes19 groups at a2ce7f7 with positive collection
of16 VM generations and their retained objects. Native capabilities still require
each installation's actual configured probes. The combined installation and
retained volume/VM coverage is recorded in the published M6 report.

GoldenHoop keeps the complete M0-M6 target. The independent APIs do not promise upstream SDK compatibility. Reference comparisons use the inspected OpenSandbox revision 8af823ed83f71209772d334df73626f90dd72496; a declaration or test fixture is not proof that a runtime works.

## Stateful code languages

The pinned reference [SupportedLanguage declaration](https://github.com/opensandbox-group/OpenSandbox/blob/8af823ed83f71209772d334df73626f90dd72496/sdks/code-interpreter/python/src/code_interpreter/models/code.py#L26) names six languages. GoldenHoop implements and verifies native stateful adapters for all six. Java startup fix e96da9f passes the complete [runc API gate](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45459741064/agent-runc/api-runc.json), [gVisor API gate](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45459741064/agent-runsc/api-runsc.json) and [S3-compatible API gate](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/ci-45459740159/api-s3/api-s3.json), with 28, 28 and 31 groups respectively. All four clients complete every language. Fresh profiles require CodeContexts plus an explicitly probed `code_languages` entry; missing/legacy entries grant no language. A command launching an interpreter is not evidence of a stateful context.

| Language | Current GoldenHoop evidence | Remaining work |
| --- | --- | --- |
| Python | Actual private/public contexts, state/replay/cancellation/recovery, child kernel and four clients on runc/gVisor; S3-backed API also passes | Preserve these gates |
| Java | Native lifecycle, driver probe, full runc/gVisor APIs and all four clients; complete S3 API gate | Preserve these gates |
| Go | Native lifecycle, driver probe, full runc/gVisor APIs and all four clients; complete S3 API gate | Preserve these gates; underlying interpreter feature limits remain explicit |
| TypeScript | Native lifecycle, driver probe, full runc/gVisor APIs and all four clients; complete S3 API gate | Preserve these gates |
| Bash | Separate Bash kernel, full runc/gVisor APIs and all four clients; complete S3 API gate | Preserve these gates |
| JavaScript | Native lifecycle, driver probe, full runc/gVisor APIs and all four clients; complete S3 API gate | Preserve these gates |

Language support must be explicit per verified image/profile. Missing dependencies or unavailable transport must not launch another language. Retain bounded decoding, authenticated messages, private connection material, separate interpreter identities, no uncertain resend, explicit kernel completion and confirmed collection. Supporting another kernel must not silently remove those boundaries. Actual language fixtures remain disposable workload dependencies; production platform code remains Rust.

## Remaining platform milestones

The isolated-child increment is verified through the full public/client contracts on runc, gVisor and the tested S3-compatible backend. All six native adapters and the complete M2 gates pass at e96da9f. At 2227e69, both 15-group trusted staged worker contracts pass actual protected DNS/policy application, finite lease renewal, tightening, pause/resume and crash recovery, alongside every retained packet gate. The [public policy and protected-creation implementation](network-policy.md) adds durable own-policy, ancestor lineage, dispatch settlement and actual environment probes. Both runtimes now pass all eight [focused public creation/five-level hierarchy groups](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-native-45787821888-archive.json). Without administrator configuration NetworkPolicy stays disabled; configured support requires actual probe application and confirmed collection. SecretInjection separately requires the actual ordinary-UID HTTP/TLS deployment probe and confirmed collection; both probes and all twenty [credential groups](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m3-native-45816391918-archive.json) pass.

M3 is accepted by the [complete combined Stage](evidence/m3-native-45839996451-archive.json) at 24e313aeacb646d067f61a993794f588d02796c3, preserving every actual runtime, network and S3 baseline. All 63 source-verified reports pass with Complete collection, including both new relative-lifetime/strong-receipt boundary cases. The [summary](evidence/m3-stage-acceptance-final-summary.json) records exact supported-profile results. Scoped/revocable API keys and durable redacted audit have focused actual HTTP/stream/storage tests. Earlier staged-worker or unsupported-kernel component evidence alone does not establish a public capability. The [actual basic Firecracker/jailer/KVM private/public path](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-native-45911958287-archive.json) now passes 23 groups with 300 verified inputs and Complete collection.

The [published M6 report](https://github.com/mark0-cn/GoldenHoop/releases/download/v0.1.0-alpha.1/m6-stage-report.json)
at `9d2fcce` ties the retained M4 and M5 evidence to the tested Linux
packages, upgrade fixtures, and installed benchmark. See the
[capability matrix](runtime-capabilities.md) for those tested profiles.
The pinned OpenSandbox revision implements GPU allocation;
[GoldenHoop's NVIDIA path](kubernetes-gpu.md) still lacks physical
allocation, compute and collection evidence. Unimplemented capabilities
and skipped hardware tests remain unverified.
