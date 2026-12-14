# Rust SDK

客户端用 goldenhoop-client 和 Tokio。先检查 capabilities。已有任务用 sandbox(id) 检查。需要自定义资源时使用 create_environment_with 和 EnvironmentOptions，跟踪创建操作。以下代码在异步函数中运行，key 为调用者保存的唯一请求键。

```rust
use goldenhoop_client::{Client, CommandSpec};
let client = Client::new(&endpoint, &token)?;
let mut lease = client.lease_environment("rust", &key).await?;
let result = client.run(lease.id(), &CommandSpec::new(["rustc", "--version"])).await;
lease.close().await?;
let output = result?;
assert_eq!(output.execution.exit_code, Some(0));
```

upload_file、upload_resumable、resume_download 保留流式传输和校验。会话使用 create_session、session_control、wait_session_control 和 session_socket。桌面用 Desktop::connect 或 Desktop::connect_or_resume。
