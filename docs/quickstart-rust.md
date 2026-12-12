# Run a sandbox with the Rust SDK

[简体中文](quickstart-rust.zh-CN.md) · [Documentation](README.md)

Install the [Rust SDK from crates.io](https://crates.io/crates/goldenhoop-client/0.1.0-beta.3)
and use it to write a file, run a command and verify cleanup. Use Rust 1.99 or newer.

**Running locally?** [Start the local service](quickstart.md#start-local-service)
and keep using the same Bash shell. **Already have a service?** Export its
`GOLDENHOOP_ENDPOINT` and `GOLDENHOOP_API_TOKEN`, set `demo=$(mktemp -d)`
for the example files, and skip to step 2. The example uses the trusted local
`local-runc-dev` profile and the cached `debian:bookworm-slim` image; on a
shared service, use an available profile and image approved by its operator.

## 2. Create the Cargo project

<a name="create-the-cargo-project"></a>

Cargo downloads the client and its dependencies when you run the example.
The manifest below pins the published beta for the native demo. For a newer service image, replace `=0.1.0-beta.3` with the exact client version in its release notes.

<!-- snippet:source rust-project -->
```bash
mkdir -p "$demo/rust-quickstart/src"
```
<!-- /snippet -->

Save this as `$demo/rust-quickstart/Cargo.toml`:

<!-- snippet:source rust-manifest -->
```toml
[package]
name = "goldenhoop-rust-quickstart"
version = "0.1.0"
edition = "2024"
rust-version = "1.99"

[dependencies]
goldenhoop-client = "=0.1.0-beta.3"
tokio = { version = "1.54", features = ["macros", "rt"] }
```
<!-- /snippet -->

## 3. Create and use a sandbox

<a name="create-and-use-a-sandbox"></a>

Save this as `$demo/rust-quickstart/src/main.rs`:

<!-- snippet:source rust-example -->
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

Run the example from the same Bash shell:

<!-- snippet:source rust-run -->
```bash
cargo run --quiet --manifest-path "$demo/rust-quickstart/Cargo.toml"
```
<!-- /snippet -->

Expected output:

<!-- snippet:source expected-output -->
```text
Hello from GoldenHoop
Sandbox cleanup: complete
```
<!-- /snippet -->

The example waits for `lease.close().await` before returning any task
error. Dropping the lease only attempts cleanup in the background. If
the example cannot confirm cleanup, keep the worker and database running
and check the sandbox ID from the error with `goldenhoop get`.

If you started the local service, [finish the demo](quickstart.md#finish-local-demo)
to remove it and the temporary project. If you connected to an existing service,
only remove the example directory you created. For more SDK operations, see
[Clients](clients.md#rust).
