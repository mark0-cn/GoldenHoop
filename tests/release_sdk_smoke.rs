use goldenhoop_client::{CleanupState, Client, CommandSpec, CreateSandbox, ExecutionState};
use std::{env, error::Error};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let client = Client::new(
        &env::var("GOLDENHOOP_ENDPOINT")?,
        &env::var("GOLDENHOOP_API_TOKEN")?,
    )?;
    let mut request = CreateSandbox::new("local-runc-dev", "debian:bookworm-slim");
    request.ttl_seconds = 120;
    let mut lease = client.lease(&request).await?;
    let id = lease.id();
    let result: Result<(), Box<dyn Error>> = async {
        client.write_file(id, "hello.txt", b"goldenhoop\n").await?;
        let out = client
            .run(id, &CommandSpec::new(["/bin/cat", "/workspace/hello.txt"]))
            .await?;
        if out.execution.state != ExecutionState::Succeeded
            || out.stdout != b"goldenhoop\n"
            || client.read_file(id, "hello.txt", 1024).await? != b"goldenhoop\n"
        {
            return Err("Rust SDK round trip failed".into());
        }
        Ok(())
    }
    .await;
    lease.close().await?;
    result?;
    if client.sandbox(id).await?.cleanup != CleanupState::Complete {
        return Err("Rust SDK cleanup incomplete".into());
    }
    Ok(())
}
