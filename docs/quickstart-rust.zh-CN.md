# 用 Rust SDK 运行沙箱

[English](quickstart-rust.md) · [文档](README.zh-CN.md)

用 Rust 创建沙箱、读写文件、执行命令，并确认沙箱已回收。

**开始前：**[启动本机服务](quickstart.zh-CN.md#start-local-service)，
确认 `local-runc-dev` 可用。使用 Rust 1.99 或更新版本。
继续使用原来的 Bash 终端，保留 `$demo`、`GOLDENHOOP_ENDPOINT` 和 `GOLDENHOOP_API_TOKEN`。

## 2. 创建 Cargo 项目

<a name="创建-cargo-项目"></a>

使用与运行中的服务来自同一份源码的 Rust 客户端。

<!-- snippet:include rust-project -->
```bash
mkdir -p "$demo/rust-quickstart/src"
```
<!-- /snippet -->

将下面的配置保存为 `$demo/rust-quickstart/Cargo.toml`：

<!-- snippet:include rust-manifest -->
```toml
[package]
name = "goldenhoop-rust-quickstart"
version = "0.1.0"
edition = "2024"
rust-version = "1.99"

[dependencies]
goldenhoop-client = { path = "../source/crates/client" }
tokio = { version = "1.54", features = ["macros", "rt"] }
```
<!-- /snippet -->

## 3. 创建并使用沙箱

<a name="创建并使用沙箱"></a>

将下面的代码保存为 `$demo/rust-quickstart/src/main.rs`：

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

在原来的 Bash 终端运行：

<!-- snippet:include rust-run -->
```bash
cargo run --quiet --manifest-path "$demo/rust-quickstart/Cargo.toml"
```
<!-- /snippet -->

预期输出：

<!-- snippet:include expected-output -->
```text
Hello from GoldenHoop
Sandbox cleanup: complete
```
<!-- /snippet -->

即使任务出错，示例也先等待 `lease.close().await`，然后再返回任务错误。
仅靠租约离开作用域只能在后台尝试回收。如果无法确认回收，保留 Worker 和数据库，
用错误中的沙箱 ID 通过 `goldenhoop get` 确认状态。

示例确认沙箱已回收后，按[结束演示](quickstart.zh-CN.md#finish-local-demo)
清理本机服务和临时项目。更多用法见 [Rust 客户端文档（英文）](clients.md#rust)。
