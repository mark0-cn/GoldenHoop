# Run a sandbox with the Rust SDK

[简体中文](quickstart-rust.zh-CN.md) · [Documentation](README.md)

Use Rust to create a sandbox, write and read a file, run a command,
and verify that the sandbox was removed.

**Before you start:** Complete [step 1 of the Quick Start](quickstart.md#1-start-the-local-service)
and verify that `local-runc-dev` is available. Use Rust 1.99 or newer
and a C compiler and linker (`build-essential` on Ubuntu).
Keep using the same Bash shell so `$demo`, `GOLDENHOOP_ENDPOINT`, and
`GOLDENHOOP_API_TOKEN` still point to the running demo.

## Create the Cargo project

Download the four matching SDK packages into the temporary demo. Cargo
will fetch their external dependencies as usual.

```bash
mkdir -p "$demo/crates" "$demo/rust-quickstart/src"
for package in goldenhoop-client goldenhoop-credentials goldenhoop-policy goldenhoop-protocol; do
  asset="$package-${release#v}.crate"
  fetch_asset "$asset" && tar -xzf "$demo/download/$asset" -C "$demo/crates" || break
done
```

Save this as `$demo/rust-quickstart/Cargo.toml`:

```toml
[package]
name = "goldenhoop-rust-quickstart"
version = "0.1.0"
edition = "2024"
rust-version = "1.99"

[dependencies]
goldenhoop-client = "=0.1.0-alpha.2"
tokio = { version = "1.54", features = ["macros", "rt"] }

[patch.crates-io]
goldenhoop-client = { path = "../crates/goldenhoop-client-0.1.0-alpha.2" }
goldenhoop-credentials = { path = "../crates/goldenhoop-credentials-0.1.0-alpha.2" }
goldenhoop-policy = { path = "../crates/goldenhoop-policy-0.1.0-alpha.2" }
goldenhoop-protocol = { path = "../crates/goldenhoop-protocol-0.1.0-alpha.2" }
```

## Create and use a sandbox

Save this as `$demo/rust-quickstart/src/main.rs`:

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
        return Err(format!("Sandbox {sandbox_id} did not report complete cleanup").into());
    }
    println!("Sandbox cleanup: complete");
    Ok(())
}
```

Run the example from the same Bash shell:

```bash
cargo run --quiet --manifest-path "$demo/rust-quickstart/Cargo.toml"
```

Expected output:

```text
Hello from GoldenHoop
Sandbox cleanup: complete
```

The example waits for `lease.close().await` before returning any task
error. Dropping the lease only attempts cleanup in the background. If
the example cannot confirm cleanup, keep the worker and database running
and check the sandbox ID from the error with `goldenhoop get`.

After seeing `Sandbox cleanup: complete`,
[finish the demo](quickstart.md#finish-the-demo) to remove the local
service and temporary project. For more SDK operations, see
[Clients](clients.md#rust).
