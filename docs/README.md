# GoldenHoop documentation

[Getting Started](#getting-started) · [Architecture](#architecture) · [Guides](#guides) · [Reference](#reference) · [Deployment](#deployment) · [Examples](#examples)

## Getting started

- [Quick Start](quickstart.md) · [中文快速开始](quickstart.zh-CN.md): start a local service and use a sandbox from Python or the CLI.
- [Rust Quick Start](quickstart-rust.md) · [Rust 快速开始](quickstart-rust.zh-CN.md): create a Cargo project, use a sandbox, and confirm cleanup.
- [API and worker configuration](control.md): configure the service beyond the tutorial.

## Architecture

- [Architecture overview](design.md): how the API, worker, runtime and sandbox agent work together.

<a name="use-goldenhoop"></a>

## Guides

- [Open an interactive session](sessions.md), [run code in a stateful context](code-contexts.md), or [retain outputs as artifacts](artifacts.md).
- [Set network policy](network-policy.md) or [configure credential access](egress-and-credentials.md).
- [Use managed volumes](managed-volumes.md), [snapshots](public-snapshot-api.md), or [templates](template-management.md) on supported profiles.

## Reference

- [Python SDK](clients.md#python), [Rust SDK](clients.md#rust), and [CLI](clients.md#cli).
- [HTTP endpoints](control.md#rest-surface) and [OpenAPI schema](../spec/domain.openapi.json).
- [Runtime capabilities and tested platforms](runtime-capabilities.md), [runtime diagnostics](diagnostics.md), and [release notes](releases/0.1.0-alpha.1.md).

<a name="deploy-and-operate"></a>

## Deployment

- [Choose a runtime](choose-runtime.md) · [运行时选型](choose-runtime.zh-CN.md): compare the profiles and their host or cluster requirements.
- Install on [one host with Docker and gVisor](single-host-installation.md), on [one KVM host with Firecracker](firecracker-installation.md), or on [Kubernetes](kubernetes-installation.md).
- [Upgrade a single host](single-host-upgrade.md).

## Examples

- [Example catalog](examples.md) · [场景示例](examples.zh-CN.md): start with your task, then follow the matching example.

## Develop and verify

- [Contributing](../CONTRIBUTING.md).
- [Project status](progress.md), [milestones](roadmap.md), and [stage acceptance reports](evidence/README.md).
- [Verification policy](verification.md) and [release procedure](m6-release-gate.md).
