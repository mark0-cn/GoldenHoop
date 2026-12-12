# GoldenHoop documentation

[简体中文](README.zh-CN.md)

[Quick start](#getting-started) · [Use GoldenHoop](#guides) ·
[Deploy](#deployment) · [Reference](#reference) · [Architecture](design.md)

## Getting started

The [Agent workspaces guide](agent-workspaces.md) covers MCP, TypeScript, desktop networking, previews, evaluation and capacity planning.

Open `/console/` on the API origin to connect with your installation token.
The console includes files, terminal sessions, desktop workspaces and snapshots.
For a prepared cluster, see the [Helm chart](helm.md).

[Use the interactive installer](interactive-installation.md#start-installer) for a local host, an existing cluster, or both.

Use either quickstart below to run a sandbox and verify its cleanup. If you have a service URL and API token, go straight to the SDK for your project.

- [Run your first sandbox with Python or the CLI](quickstart.md) · [中文快速开始](quickstart.zh-CN.md).
- [Run your first sandbox with Rust](quickstart-rust.md) · [Rust 快速开始](quickstart-rust.zh-CN.md).

<a name="use-goldenhoop"></a>

## Guides

- [Connect to an existing service](clients.md) using the [Python package on PyPI](https://pypi.org/project/goldenhoop/), the [Rust client on crates.io](https://crates.io/crates/goldenhoop-client), or the CLI in the Linux release bundle.
- [Open an interactive session](sessions.md), [run stateful Python code](clients.md#python-code-contexts), or [keep outputs after deleting a sandbox](artifacts.md#public-contract-and-clients).
- [Set network policy](network-policy.md) and [configure credential bindings](credentials.md).
- [Attach a managed volume](managed-volumes.md) to keep working on the same data, [capture a snapshot](public-snapshot-api.md) to keep a disk or VM state, or [restore an interrupted command](public-snapshot-restoration.md) from a memory snapshot. Check [profile capabilities](runtime-capabilities.md) first.
- [Create a template](template-management.md) when new sandboxes should start from the same published version.

## Examples

[Choose a task](examples.md) · [场景示例](examples.zh-CN.md).

<a name="deploy-and-operate"></a>

## Deployment

1. [Choose a runtime](choose-runtime.md) · [运行时选型](choose-runtime.zh-CN.md).
2. Install [Docker with gVisor on one host](single-host-installation.md), [Firecracker on a KVM host](firecracker-installation.md), or [on Kubernetes](kubernetes-installation.md).
3. Use [runtime diagnostics](diagnostics.md) to check your installation, or follow the [single-host upgrade guide](single-host-upgrade.md).
4. [Set installation quotas, back up storage and schedule a recovery drill](operations.md).

## Reference

- [SDKs and CLI](clients.md), [HTTP endpoints](control.md#rest-surface), and the [OpenAPI schema](../spec/domain.openapi.json).
- [Service configuration](control.md), [runtime capabilities and tested platforms](runtime-capabilities.md), and [release process](development/release.md).

## Architecture

[Read the developer architecture guide](design.md) to follow a sandbox request,
see which component owns each step, and find the corresponding Rust crates.

## Develop and verify

[Maintainer documentation](development/README.md) covers implementation,
acceptance and release procedures.
Use the [performance dashboard](performance.md) to compare manual single-host benchmarks.
