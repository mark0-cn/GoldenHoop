# GoldenHoop documentation

Start with the guide that matches what you want to do.

| I want to … | Start here |
| --- | --- |
| Run one sandbox on my machine | [Docker quickstart](quickstart.md) · [中文快速开始](quickstart.zh-CN.md) |
| Run GoldenHoop as a service | [Single host with gVisor](single-host-installation.md) · [Firecracker on KVM](firecracker-installation.md) · [Kubernetes](kubernetes-installation.md) |
| Call a running service | [Python, Rust, and CLI examples](clients.md) · [HTTP endpoints](control.md#rest-surface) · [OpenAPI schema](../spec/domain.openapi.json) |
| Choose a runtime or find out what it supports | [Runtime and capability matrix](runtime-capabilities.md) |
| Upgrade an installation | [Single-host upgrade](single-host-upgrade.md) |

## Use GoldenHoop

- [Run commands and work with files](clients.md), or [open an interactive session](sessions.md).
- [Run code in a stateful context](code-contexts.md) and [retain outputs as artifacts](artifacts.md).
- [Set network policy](network-policy.md), [configure credential access](egress-and-credentials.md), or [inspect runtime diagnostics](diagnostics.md).
- [Use managed volumes](managed-volumes.md), [snapshots](public-snapshot-api.md), or [templates](template-management.md) on supported profiles.

## Develop and verify

- [Contributing](../CONTRIBUTING.md) and [architecture](design.md).
- [Project status](progress.md), [milestones](roadmap.md), and [stage acceptance reports](evidence/README.md).
- [Verification policy](verification.md) and [release procedure](m6-release-gate.md).
