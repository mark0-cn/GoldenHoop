# Run your first sandbox with Rust

[简体中文](quickstart-rust.zh-CN.md) · [Python quickstart](quickstart.md)

Use Rust 1.99 or newer and Bash. First [connect to your service](quickstart.md#1-connect-to-a-service) to set `GOLDENHOOP_ENDPOINT`, `GOLDENHOOP_API_TOKEN`, `GOLDENHOOP_PROFILE`, `GOLDENHOOP_IMAGE` and `$demo`. If you need a local service, [install one](getting-started.md) or [start a temporary demo](quickstart.md#start-local-service).

## 2. Create the Cargo project

<a name="create-the-cargo-project"></a>

Keep the same shell. The manifest matches the [published installer](download.md#installer). For a different service version, use the exact [client crate](https://crates.io/crates/goldenhoop-client/0.1.0-beta.5) from its release notes.

<!-- snippet:source rust-project -->
```bash
mkdir -p "$demo/rust-quickstart/src"
```
<!-- /snippet -->

Save the manifest as `$demo/rust-quickstart/Cargo.toml`.

<!-- snippet:source rust-manifest -->
```toml
[package]
name = "goldenhoop-rust-quickstart"
version = "0.1.0"
edition = "2024"
rust-version = "1.99"

[dependencies]
goldenhoop-client = "=0.1.0-beta.5"
tokio = { version = "1.54", features = ["macros", "rt"] }
```
<!-- /snippet -->

## 3. Create and use a sandbox

<a name="create-and-use-a-sandbox"></a>

Save the example as `$demo/rust-quickstart/src/main.rs`. It writes a file, runs `cat` and reads the file back. The example waits for `lease.close()` before returning a task error, so failures still trigger cleanup.

<!-- snippet:source rust-example -->
```rust
use std::{env, error::Error};

use goldenhoop_client::{
    CleanupState, Client, CommandSpec, CreateSandbox, ExecutionState, SandboxState,
};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let endpoint = env::var("GOLDENHOOP_ENDPOINT")?;
    let token = env::var("GOLDENHOOP_API_TOKEN")?;
    let client = Client::new(&endpoint, &token)?;
    let mut spec = CreateSandbox::new(env::var("GOLDENHOOP_PROFILE")?, env::var("GOLDENHOOP_IMAGE")?);
    spec.ttl_seconds = 300;
    let mut lease = client.lease(&spec).await?;
    let id = lease.id();
    let message = b"Hello from GoldenHoop\n";

    let work: Result<(), Box<dyn Error>> = async {
        client.write_file(id, "hello.txt", message).await?;
        let command = CommandSpec::new(["/bin/cat", "/workspace/hello.txt"]);
        let output = client.run(id, &command).await?;
        if output.execution.state != ExecutionState::Succeeded || output.stdout != message {
            return Err(format!("Command failed in {id}").into());
        }
        if client.read_file(id, "hello.txt", 1024).await? != message {
            return Err(format!("File mismatch in {id}").into());
        }
        Ok(())
    }.await;

    lease.close().await.map_err(|e| format!("Cleanup unconfirmed for {id}: {e}"))?;
    work?;
    let record = client.sandbox(id).await?;
    if record.state != SandboxState::Terminated || record.cleanup != CleanupState::Complete {
        return Err(format!("Cleanup unconfirmed for {id}").into());
    }
    print!("{}", std::str::from_utf8(message)?);
    println!("Sandbox cleanup: complete");
    Ok(())
}
```
<!-- /snippet -->

Run the project. Cargo downloads the dependencies on first use.

<!-- snippet:source rust-run -->
```bash
cargo run --quiet --manifest-path "$demo/rust-quickstart/Cargo.toml"
```
<!-- /snippet -->

A successful run prints both lines.

<!-- snippet:source expected-output -->
```text
Hello from GoldenHoop
Sandbox cleanup: complete
```
<!-- /snippet -->

If cleanup is unconfirmed, inspect the sandbox ID with `goldenhoop get` and leave the worker running. If you started a temporary service, [finish the demo](quickstart.md#finish-local-demo).

[More Rust operations](clients.md#rust) · [Agent workspaces](agent-workspaces.md)
