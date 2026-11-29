# GoldenHoop

A Rust agent sandbox platform with explicit runtime capabilities, independent APIs, and auditable execution.

## Project status

**M0-M3 are accepted for the tested Linux runc-development and gVisor configurations. The combined Stage also preserves the S3-compatible API/artifact baseline. M3 includes protected five-level sandboxes, default-deny egress, live policy recovery, transparent bound HTTP/TLS credentials, scoped/revocable keys and durable redacted audit. Basic local Firecracker lifecycle now has actual KVM evidence; the overall M4-M6 release gates remain unaccepted.**

Code contexts have durable public APIs and Rust/Python/CLI bindings. Python's existing runc/gVisor and S3-compatible loops pass, including restart recovery and cleanup. New Python, Java, Go, TypeScript, Bash and JavaScript adapters use [explicitly probed language support](docs/code-languages.md) from a cached kernel image; support is disabled by default. [Isolated child sandboxes](docs/isolated-sessions.md) add reserved resources, inherited lifecycle and immutable feature ceilings, behind a separate actual runtime probe. See [current verification](docs/progress.md).

The [reference coverage checklist](docs/reference-coverage.md) retains the Java, Go, TypeScript, Bash and JavaScript context adapters and all M4-M6 release gates. An installed interpreter or a skipped runtime test is not a completed feature.

[Versioned network policy and optional protected creation](docs/network-policy.md) distinguish durable intent from actual native application. Without administrator network configuration, `NetworkPolicy` remains disabled. A configured worker publishes support only after actual application and confirmed probe collection. [M3 credentials and audit](docs/m3-delivery.md) require a private vault and an actual ordinary-UID HTTP/TLS receiver probe before advertising `SecretInjection`; missing or failed probes withhold it. The combined Stage accepts these native gates on the tested configurations; each deployment still needs its configured actual probes.

The full target includes local containers, Firecracker microVMs, and Kubernetes; command and file execution; terminals and code contexts; network policy and credential brokering; snapshots, templates, warm pools, batches, and diagnostics.

Runtime support is declared per profile and checked against the host. Missing isolation must fail closed. A successful unit test is not evidence of a working isolation boundary.

The opt-in [basic local Firecracker profile](docs/m4-delivery.md) passes actual jailed bootstrap and the shared API/Python SDK/Rust CLI contract, including worker SIGKILL recovery and independent expiry. Basic commands, files, pause, no-NIC isolation and retained artifacts are published after actual probes. [The trusted image parent](docs/image-preparation.md) connects immutable source acquisition, host resource checks, isolated offline conversion and private disk storage. Each image, snapshot and template component retains its own evidence; combined M4 acceptance remains required.

The [public rootfs lifecycle](docs/rootfs-public.md) passes14 configured-image
and15 prepared-origin actual KVM groups. Prepared captures retain original image
identity after image GC through independent boots, content GC, recapture and
manager/worker recovery, with Complete collection. Each installation publishes
RootfsSnapshot only after its actual pinned-inspector probe. Volume support and
combined M4 acceptance remain required.

[Public snapshot interfaces](docs/public-snapshot-api.md) now include gateway
capture admission, stored reads, pagination and durable deletion, with source
authorization and Rust/Python/CLI methods. Native MemorySnapshot requires a
configured [actual RAM continuation and collection probe](docs/native-memory-capability.md).
Its separate [public KVM gate](docs/evidence/m4-public-memory-acceptance-summary.json)
passes14 actual groups with source-verified Complete collection on the configured
baseline image. The
[restoration bridge](docs/public-snapshot-restoration.md) implements one new target,
retained execution/event/cancel bindings and native late-target closure. Snapshot
deletion requires positive source and target collection.

[Public native template startup](docs/template-startup.md) is accepted at a2ce7f7:
19 actual KVM groups and1079 Rust/86 SDK CI checks verify original execution,
failure/cancel/absolute expiry, parallel ordinary work, lost-ACK recovery,
independent residents after source/content/pin GC, and captured RAM continuation/
recovery/failure without replay. All16 VM generations and their retained objects
are positively collected. TemplateStartup is advertised only after each
installation's current independent-task/full-boot probe passes and is collected.
This accepts the startup component; volumes and complete M4-M6 remain required.

## Development

    cargo fmt --all --check
    cargo clippy --workspace --all-targets -- -D warnings
    cargo test --workspace
    cargo run -p goldenhoop-protocol --example export_schema

- [Architecture and decisions](docs/design.md)
- [Milestones and acceptance](docs/roadmap.md)
- [Verification policy](docs/verification.md)
- [Implementation progress](docs/progress.md)
- [Agent execution and actual-runtime tests](docs/agent.md)
- [Local Docker driver and expiration worker](docs/docker.md)
- [Run the authenticated API and runtime worker](docs/control.md)
- [Rust/Python SDKs and client CLI](docs/clients.md)
- [Code-language images and actual capability probes](docs/code-languages.md)
- [Runtime diagnostics](docs/diagnostics.md)
- [Retained artifacts and storage](docs/artifacts.md)
- [Native lifecycle and image preparation](docs/m4-delivery.md)
- [Template allocation and startup continuation](docs/template-startup.md)
- [Interactive sessions, terminal sockets and recovery](docs/sessions.md)
- [Code context implementation and remaining work](docs/code-contexts.md)
- [中文说明](README.zh-CN.md)

## License

Apache-2.0. This is an independent project. OpenSandbox is a functional reference; its API and SDK compatibility are not project requirements.
