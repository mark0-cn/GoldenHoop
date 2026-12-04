# GoldenHoop

[简体中文](README.zh-CN.md)

**Run AI agents in isolated Linux workspaces on your own infrastructure.**

GoldenHoop is a sandbox service written in Rust. Agents can execute
commands and exchange files through an HTTP API, a CLI, or the
Python and Rust SDKs.

[Documentation](https://mark0-cn.github.io/GoldenHoop/) · [Quick Start](docs/quickstart.md) · [SDKs](docs/clients.md) · [Examples](docs/examples.md) · [Kubernetes](docs/kubernetes-installation.md) · [Releases](https://github.com/mark0-cn/GoldenHoop/releases)

## Install GoldenHoop

The service image targets Linux x86-64. On Windows, macOS or Linux ARM64, connect with the Python or Rust SDK; the client only needs a service URL and token. The pins below match the published beta. For newer servers use the SDK versions in their release notes.

| What you have | Start here |
| --- | --- |
| A Linux x86-64 host with Docker | [Start GoldenHoop with Docker Compose](docs/quickstart.md#docker-compose). Choose a release with a `goldenhoop-compose.yaml` asset. Its `server-v…` image includes the API, worker and CLI. For **v0.1.0-beta.1**, use the [native host package](docs/quickstart.md#download-release); that release shipped only the sandbox agent on Docker Hub. |
| A service URL and token, and a Python project | In your virtual environment, run `python -m pip install "goldenhoop==0.1.0b1"` ([PyPI](https://pypi.org/project/goldenhoop/0.1.0b1/)). Follow the [Python example](docs/quickstart.md#2-install-the-python-sdk). |
| A service URL and token, and a Rust project | Run `cargo add goldenhoop-client@=0.1.0-beta.1` ([crates.io](https://crates.io/crates/goldenhoop-client/0.1.0-beta.1)). See the [complete Cargo example](docs/quickstart-rust.md#create-the-cargo-project). |

## Features

| Feature | What it lets you do |
| --- | --- |
| [Commands and files](docs/clients.md) | Give an agent a workspace with resource limits and an expiration time. |
| [Network controls](docs/network-policy.md) | Start with networking disabled by default and configure access on profiles that support it. |
| [Runtime profiles](docs/runtime-capabilities.md) | Run locally or deploy on Kubernetes with an isolation runtime that fits your host. |
| [Retained artifacts](docs/artifacts.md) | Keep a result after the sandbox is removed when artifact storage is configured. |

<a name="run-your-first-command"></a>

## Getting started

For a local demo, follow the [service setup](docs/quickstart.md#start-local-service)
and keep the same Bash shell for either example. The examples use the
`local-runc-dev` profile for trusted workloads. If someone already hosts
GoldenHoop for you, [connect to their service](docs/clients.md) instead.

### Python

[Install the Python SDK](docs/quickstart.md#2-install-the-python-sdk).
Save the code below as `$demo/quickstart.py`:

<!-- snippet:include python-example -->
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
<!-- /snippet -->

Run the Python example:

<!-- snippet:include python-run -->
```bash
"$demo/venv/bin/python" "$demo/quickstart.py"
```
<!-- /snippet -->

### Rust

[Set up the Cargo project](docs/quickstart-rust.md#create-the-cargo-project)
with the Rust SDK from crates.io. Save the code below as
`$demo/rust-quickstart/src/main.rs`:

<!-- snippet:include rust-example -->
```rust
use std::{env, error::Error};

use goldenhoop_client::{
    CleanupState, Client, CommandSpec, CreateSandbox, ExecutionState, SandboxState,
};

const MESSAGE: &[u8] = b"Hello from GoldenHoop\n";

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let endpoint = env::var("GOLDENHOOP_ENDPOINT")?;
    let token = env::var("GOLDENHOOP_API_TOKEN")?;
    let client = Client::new(&endpoint, &token)?;

    let mut request = CreateSandbox::new("local-runc-dev", "debian:bookworm-slim");
    request.ttl_seconds = 300;
    let mut lease = client.lease(&request).await?;
    let sandbox_id = lease.id();

    let work: Result<(), Box<dyn Error>> = async {
        client.write_file(sandbox_id, "hello.txt", MESSAGE).await?;
        let command = CommandSpec::new(["/bin/cat", "/workspace/hello.txt"]);
        let output = client.run(sandbox_id, &command).await?;
        if output.execution.state != ExecutionState::Succeeded || output.stdout != MESSAGE {
            return Err("The sandbox command did not return the expected output".into());
        }
        if client.read_file(sandbox_id, "hello.txt", 1024).await? != MESSAGE {
            return Err("The sandbox file did not match".into());
        }
        print!("{}", std::str::from_utf8(&output.stdout)?);
        Ok(())
    }
    .await;

    if let Err(error) = lease.close().await {
        return Err(format!("Cleanup was not confirmed for sandbox {sandbox_id}: {error}").into());
    }
    work?;

    let record = client.sandbox(sandbox_id).await?;
    if record.state != SandboxState::Terminated || record.cleanup != CleanupState::Complete {
        return Err(format!(
            "Sandbox {sandbox_id}: expected terminated/complete, got {:?}/{:?}",
            record.state, record.cleanup
        )
        .into());
    }
    println!("Sandbox cleanup: complete");
    Ok(())
}
```
<!-- /snippet -->

Run the Rust example:

<!-- snippet:include rust-run -->
```bash
cargo run --quiet --manifest-path "$demo/rust-quickstart/Cargo.toml"
```
<!-- /snippet -->

Expected output for either example:

<!-- snippet:include expected-output -->
```text
Hello from GoldenHoop
Sandbox cleanup: complete
```
<!-- /snippet -->

Then [finish the demo](docs/quickstart.md#finish-the-demo) to stop the
local service and remove the demo files.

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

The release includes prebuilt Linux x86-64 binaries. The NVIDIA path on
`main` has not passed hardware acceptance.

## Contribute

Start with the [architecture guide](docs/design.md) for a tour of the request path and the Rust workspace.
See [Contributing](CONTRIBUTING.md) for development checks and
[Security](SECURITY.md) for private vulnerability reports.
GoldenHoop is written in Rust and licensed under [Apache-2.0](LICENSE).
It is an independent project and uses its own API and SDKs.
