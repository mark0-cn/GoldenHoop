# GoldenHoop

[简体中文](README.zh-CN.md) · [Quickstart](docs/quickstart.md) · [Documentation](docs/README.md) · [Releases](https://github.com/mark0-cn/GoldenHoop/releases)

GoldenHoop is a self-hosted sandbox for AI agents. Give an agent its own
Linux workspace so it can run commands and read or write files through an
HTTP API, a CLI, or the Rust and Python SDKs.

Set resource limits and an expiration time for each sandbox. Sandboxes
start without network access in the default setup. Available features
depend on the runtime and its configuration.

## Run your first command

Follow the [Docker quickstart](docs/quickstart.md) to start the service on
a Linux host. With the demo running, create a sandbox, run a command, and
delete it:

```bash
sandbox_id=$(goldenhoop create --profile local-runc-dev --image debian:bookworm-slim --ttl 300 | jq -er '.sandbox.id')
goldenhoop exec "$sandbox_id" -- /bin/echo 'Hello from GoldenHoop'
goldenhoop delete "$sandbox_id"
```

The command prints `Hello from GoldenHoop`. Use the Docker development
profile for trusted local workloads.

## Connect to an existing service

Have a service URL and an API token? Connect with the
[CLI](docs/clients.md#cli), [Python SDK](docs/clients.md#python),
[Rust SDK](docs/clients.md#rust), or [HTTP API](docs/control.md#rest-surface).

## Deploy GoldenHoop

[Choose a runtime](docs/choose-runtime.md) based on the host you have and
the isolation you need. The guide links to the installation steps for
Docker with gVisor, Firecracker on a KVM host, and Kubernetes.

The published [Alpha](https://github.com/mark0-cn/GoldenHoop/releases/tag/v0.1.0-alpha.1)
targets Linux x86-64 execution hosts and does not offer GPU support.
The NVIDIA path on `main` has not passed hardware acceptance.

## Contribute

See [Contributing](CONTRIBUTING.md) for development checks and
[Security](SECURITY.md) for private vulnerability reports.
GoldenHoop is written in Rust and licensed under [Apache-2.0](LICENSE).
It is an independent project and uses its own API and SDKs.
