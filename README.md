# GoldenHoop

[简体中文](README.zh-CN.md)

**Run AI agents in isolated Linux workspaces on your own infrastructure.**

GoldenHoop is a sandbox service written in Rust. Agents can execute
commands and exchange files through an HTTP API, a CLI, or the
Python and Rust SDKs.

[Quick Start](docs/quickstart.md) · [SDKs](docs/clients.md) · [Examples](docs/examples.md) · [Kubernetes](docs/kubernetes-installation.md) · [Documentation](docs/README.md) · [Releases](https://github.com/mark0-cn/GoldenHoop/releases)

## Features

| Feature | What it lets you do |
| --- | --- |
| [Commands and files](docs/clients.md) | Give an agent a workspace with resource limits and an expiration time. |
| [Network controls](docs/network-policy.md) | Start with networking disabled by default and configure access on profiles that support it. |
| [Runtime profiles](docs/runtime-capabilities.md) | Run locally or deploy on Kubernetes with an isolation runtime that fits your host. |
| [Retained artifacts](docs/artifacts.md) | Keep a result after the sandbox is removed when artifact storage is configured. |

<a name="run-your-first-command"></a>

## Getting started

Choose the [Python Quick Start](docs/quickstart.md) or the
[Rust Quick Start](docs/quickstart-rust.md). Both use the same local service.

To run the Python example below, start the local service and install its
matching Python SDK as shown in the [Quick Start](docs/quickstart.md).
Save this as `quickstart.py` in the
demo directory and run `"$demo/venv/bin/python" "$demo/quickstart.py"` in
the same shell. The Docker development profile is for trusted local
workloads.

```python
import os

from goldenhoop import Client, Command, CreateSandbox

with Client(
    os.environ["GOLDENHOOP_ENDPOINT"],
    os.environ["GOLDENHOOP_API_TOKEN"],
) as client:
    spec = CreateSandbox("local-runc-dev", "debian:bookworm-slim", ttl_seconds=300)
    with client.lease(spec) as sandbox:
        sandbox_id = sandbox.id
        message = b"Hello from GoldenHoop\n"
        client.write_file(sandbox_id, "hello.txt", message)

        result = client.run(sandbox_id, Command(["/bin/cat", "/workspace/hello.txt"]))
        if result.execution["state"] != "succeeded" or result.stdout != message:
            raise RuntimeError("The sandbox command did not return the expected output")
        if client.read_file(sandbox_id, "hello.txt") != message:
            raise RuntimeError("The sandbox file did not match")
        print(result.stdout.decode(), end="")

    record = client.sandbox(sandbox_id)
    if record["state"] != "terminated" or record["cleanup"] != "complete":
        raise RuntimeError(f"Cleanup has not completed for sandbox {sandbox_id}")
    print("Sandbox cleanup: complete")
```

The example prints `Hello from GoldenHoop` and `Sandbox cleanup: complete`.

## Examples

[Browse the examples](docs/examples.md) to run a one-off task, keep its
output after deletion, or use a stateful Python context.

<a name="connect-to-an-existing-service"></a>

## SDKs and CLI

Use the [Python SDK](docs/clients.md#python), [Rust SDK](docs/clients.md#rust),
[CLI](docs/clients.md#cli), or [HTTP API](docs/control.md#rest-surface).
For an existing service, use its URL and your API token.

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
