# GoldenHoop documentation

Start with the guide that matches your task.

| I want to … | Start here |
| --- | --- |
| Run my first sandbox | [Docker quickstart](quickstart.md) · [中文快速开始](quickstart.zh-CN.md) |
| Connect to a running service | [CLI, Python, and Rust examples](clients.md) · [HTTP API](control.md#rest-surface) |
| Choose a runtime and deploy it | [Runtime selection](choose-runtime.md) · [运行时选型](choose-runtime.zh-CN.md) |

## Use GoldenHoop

- [Run commands and work with files](clients.md), or [open an interactive session](sessions.md).
- [Run code in a stateful context](code-contexts.md) and [retain outputs as artifacts](artifacts.md).
- [Use managed volumes](managed-volumes.md), [snapshots](public-snapshot-api.md), or [templates](template-management.md) on supported profiles.

## Deploy and operate

- [Docker and gVisor on one host](single-host-installation.md), [native Firecracker on KVM](firecracker-installation.md), or [Kubernetes](kubernetes-installation.md). Each guide shows how to verify the deployed profile.
- [Upgrade a single host](single-host-upgrade.md), [set network policy](network-policy.md), or [configure credential access](egress-and-credentials.md).

## Reference

- [HTTP endpoints](control.md#rest-surface) and [OpenAPI schema](../spec/domain.openapi.json).
- [Runtime capabilities and tested platforms](runtime-capabilities.md), [runtime diagnostics](diagnostics.md), and [release notes](releases/0.1.0-alpha.1.md).

## Develop and verify

- [Contributing](../CONTRIBUTING.md) and [architecture](design.md).
- [Project status](progress.md), [milestones](roadmap.md), and [stage acceptance reports](evidence/README.md).
- [Verification policy](verification.md) and [release procedure](m6-release-gate.md).
