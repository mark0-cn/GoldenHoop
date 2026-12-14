# 用 Rust 运行第一个沙箱

[English](quickstart-rust.md) · [Python 快速开始](quickstart.zh-CN.md)

准备 Rust 1.99 及以上版本和 Bash。先[连接服务](quickstart.zh-CN.md#1-连接服务)，设置 `GOLDENHOOP_ENDPOINT`、`GOLDENHOOP_API_TOKEN`、`GOLDENHOOP_PROFILE`、`GOLDENHOOP_IMAGE` 和临时目录 `$demo`。还没有服务可以[首次安装](getting-started.zh-CN.md)，也可以[启动临时演示](quickstart.zh-CN.md#start-local-service)。

## 2. 创建 Cargo 项目

<a name="创建-cargo-项目"></a>

在同一个终端运行下方命令。依赖版本与[发布版安装向导](download.zh-CN.md#installer)匹配。接入其他版本时，按发布说明修改[客户端依赖](https://crates.io/crates/goldenhoop-client/0.1.0-beta.5)。

<!-- snippet:include rust-project -->
```bash
mkdir -p "$demo/rust-quickstart/src"
```
<!-- /snippet -->

把依赖清单保存为 `$demo/rust-quickstart/Cargo.toml`。

<!-- snippet:include rust-manifest -->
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

## 3. 创建并使用沙箱

<a name="创建并使用沙箱"></a>

将代码保存为 `$demo/rust-quickstart/src/main.rs`。它会写入文件、执行 `cat` 并读回文件。程序先等待 `lease.close()` 完成，再返回任务错误，确保执行失败时也能发起回收。

<!-- snippet:include rust-example -->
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

运行项目。Cargo 会在第一次运行时下载依赖。

<!-- snippet:include rust-run -->
```bash
cargo run --quiet --manifest-path "$demo/rust-quickstart/Cargo.toml"
```
<!-- /snippet -->

运行成功后会打印以下两行。

<!-- snippet:include expected-output -->
```text
Hello from GoldenHoop
Sandbox cleanup: complete
```
<!-- /snippet -->

如果看到 `Cleanup unconfirmed`，系统还没确认资源已释放。保持执行任务的后台服务（Worker）运行，用 `goldenhoop get` 加上错误信息中的沙箱 ID 查询进度。启动了临时服务的用户请按[结束演示](quickstart.zh-CN.md#finish-local-demo)收尾。

[更多 Rust 用法](clients.zh-CN.md#rust) · [Agent 工作区](agent-workspaces.zh-CN.md)
