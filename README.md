# GoldenHoop

[简体中文](README.zh-CN.md) · [Quickstart](docs/quickstart.md) · [Documentation](docs/README.md) · [Releases](https://github.com/mark0-cn/GoldenHoop/releases)

GoldenHoop is a self-hosted sandbox for AI agents. Give an agent its own
Linux workspace so it can run commands and read or write files through an
HTTP API, a CLI, or the Rust and Python SDKs.

Set resource limits and an expiration time for each sandbox. Sandboxes
start without network access in the default setup. Available features
depend on the runtime and its configuration.

## Run your first command

Start the local Docker demo with the [quickstart](docs/quickstart.md).
With the demo running, create a sandbox, run a command, and delete it:

```bash
sandbox_id=$(goldenhoop create --profile local-runc-dev --image debian:bookworm-slim --ttl 300 | jq -er '.sandbox.id')
goldenhoop exec "$sandbox_id" -- /bin/echo 'Hello from GoldenHoop'
goldenhoop delete "$sandbox_id"
```

The command prints `Hello from GoldenHoop`. Use the Docker development
profile for trusted local workloads.

## Deploy GoldenHoop

- **One Linux host:** [Install with Docker and gVisor](docs/single-host-installation.md), or [set up Firecracker](docs/firecracker-installation.md) on a host with KVM.
- **A cluster:** [Install on Kubernetes](docs/kubernetes-installation.md); see the [runtime matrix](docs/runtime-capabilities.md) for tested gVisor, Kata and Firecracker profiles.
- **An existing service:** [Connect from Python, Rust, the CLI, or HTTP](docs/README.md#use-goldenhoop).

The current [release](https://github.com/mark0-cn/GoldenHoop/releases/tag/v0.1.0-alpha.1)
is an alpha for Linux x86-64 execution hosts. **NVIDIA GPU support has
not passed hardware acceptance.**

## Contribute

See [Contributing](CONTRIBUTING.md) for development checks and
[Security](SECURITY.md) for private vulnerability reports.
GoldenHoop is written in Rust and licensed under [Apache-2.0](LICENSE).
It is an independent project and uses its own API and SDKs.
