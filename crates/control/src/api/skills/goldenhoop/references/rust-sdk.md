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

用 `lease.is_owned()` 确认资源归属。幂等重放得到的句柄只借用沙箱，关闭句柄不会终止原任务。收到 `SandboxObservation` 时用原操作 ID 继续查询。读取统一配额用 `quota_report()`，单实例限额变更需带该成员的版本。

## 统一沙箱

```rust
use goldenhoop_client::{LaunchSandbox, SandboxPersistence};
let mut spec = LaunchSandbox::new("rust");
spec.persistence = SandboxPersistence::Files;
let started = client.launch_sandbox(&spec, launch_key).await?;
let current = client.sandbox_binding(started.id).await?;
if current.state == "running" && current.sandbox_id == started.sandbox_id {
    let run_id = current.sandbox_id.ok_or("no current run")?;
    let sandbox = client.sandbox(run_id).await?;
}
```

先核实环境和授权，重试沿用 launch_key。保存时用 `client.sandbox_action(current.id, &current.action("save")).await?`。修改变量用 set_sandbox_variables 和 SandboxVariables。

配对凭据可调用 `let current = client.agent_connect(logical_id, None, false, "rust").await?;`。用 `current.run_id()?` 获取正在运行的实例。保存时调用 `client.agent_save(&current, &request_key).await?`，核对版本和代数。

使用 `Client::launch_qemu` 固定已发布的镜像版本 UUID。通过 `sandbox_catalog` 核对是否支持 Guest Agent 和整机磁盘，显式设置 desktop。只从已确认的 binding 构造生命周期请求。
